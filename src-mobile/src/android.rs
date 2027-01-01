//! What only the Android build needs: the Keystore-backed secret store and
//! the hook that lets `rustls-platform-verifier` reach Android's certificate
//! verifier.
//!
//! Both go through JNI with the `JavaVM` and `Context` that Tauri's Android
//! shell registers with `ndk-context` before the Rust side starts. The
//! store is opened when a command first needs a secret (listing the paired
//! servers on the first screen does), and the verifier is set up when the relay's dependencies are first built
//! ([`crate::relay::native_deps`]).
//!
//! Nothing here can be unit-tested on a desktop host; `make android-smoke`
//! and the device checks in `src-mobile/README.md` ("Build for Android")
//! cover it.

use std::sync::Arc;

use claudette::device_identity::{IdentityError, KEYCHAIN_SERVICE, KeychainStore, SecretStore};
use jni::objects::{JObject, JValue};

use crate::secret_storage::{
    Found, Health, Keys, Platform, VerifiedStore, key_exists, refuse_unread,
};

/// The named store this app keeps its secrets in: a SharedPreferences file
/// `keyring-claudette.xml`, each value encrypted with an AES-GCM key of the
/// same name that the Android Keystore generates and never exports. A name
/// of our own keeps it apart from any other library's default store.
const STORE_NAME: &str = "claudette";

/// The SharedPreferences file and the Keystore alias the store crate derives
/// from [`STORE_NAME`] (its `by_store` module documents both).
const STORE_FILE: &str = "keyring-claudette";

/// A key of our own in that file, for [`store_is_on_disk`]. The store crate
/// ignores entries that are not credential ids.
const WRITE_CHECK_KEY: &str = "lastWriteCheck";

fn open_store() -> Result<Arc<keyring_core::CredentialStore>, keyring_core::Error> {
    refuse_unread(store_file_exists, store_reads_empty)?;
    let config = std::collections::HashMap::from([("name", STORE_NAME)]);
    Ok(android_native_keyring_store::Store::new_with_configuration(
        &config,
    )?)
}

/// The Android Keystore-backed store for the relay device identity, the
/// relay tokens and the paired servers' session tokens (D35 on #1111).
///
/// The key never leaves the Keystore, so the file is useless on another
/// phone; `android/AndroidManifest.overlay.xml` also keeps the file out of
/// backups and device transfers, so a restore never brings back values
/// without their key. The store needs no user authentication: like the iOS
/// items (`AfterFirstUnlockThisDeviceOnly`), a secret must be readable when
/// the app reconnects on its own.
///
/// Opening is idempotent and reads no credential. If the file holds
/// credentials but its key is gone, opening fails (never "no item"), so a
/// lost key cannot silently rotate the device identity; the user is offered
/// a way out ([`crate::secret_storage`]). A write is an error unless it
/// reached the disk.
pub fn keystore_store() -> Result<impl SecretStore, IdentityError> {
    let store = open_store().map_err(|e| IdentityError::KeychainUnavailable(e.to_string()))?;
    Ok(VerifiedStore::new(
        KeychainStore::with_credential_store(
            store,
            KEYCHAIN_SERVICE,
            // The store takes no entry modifiers.
            &[],
        ),
        store_is_on_disk,
    ))
}

/// Android's side of [`crate::secret_storage`].
pub struct Keystore;

impl Platform for Keystore {
    fn health(&self) -> Health {
        // Looking up an item reads the key too: an open store is kept for
        // the life of the process, so opening it again would not notice a
        // key that went since. The account does not exist.
        let outcome = open_store().and_then(|store| {
            store
                .build(KEYCHAIN_SERVICE, "store-check", None)?
                .get_secret()
                .map(|_| ())
        });
        Health::of(outcome, || {
            Ok(Found {
                key: key_exists(&AndroidKeys, STORE_FILE)?,
                file: store_file_exists()?,
            })
        })
    }

    /// The file first: a key without a file is still reported as lost, so
    /// a wipe that stops halfway can be run again.
    fn wipe(&self) -> Result<(), String> {
        with_app(|env, app| {
            let name = env.new_string(STORE_FILE)?;
            let deleted = env
                .call_method(
                    app,
                    "deleteSharedPreferences",
                    "(Ljava/lang/String;)Z",
                    &[JValue::Object(&name)],
                )?
                .z()?;
            if !deleted {
                return Ok(false);
            }
            Ok(true)
        })
        .and_then(|deleted| match deleted {
            // No error if there is no such key.
            true => AndroidKeys.delete(STORE_FILE),
            false => Err("Android did not delete the store's file".into()),
        })
    }
}

/// Whether the store's file is on disk, asked of the file system:
/// `SharedPreferences` answers from memory, and takes a file it could not
/// read for an empty one. While Android writes the file, the previous one
/// is there as `.bak`.
fn store_file_exists() -> Result<bool, String> {
    let dir = with_app(|env, app| {
        let dir = env
            .call_method(app, "getDataDir", "()Ljava/io/File;", &[])?
            .l()?;
        let path = env
            .call_method(&dir, "getPath", "()Ljava/lang/String;", &[])?
            .l()?;
        Ok(String::from(env.get_string(&path.into())?))
    })?;
    let file = std::path::Path::new(&dir)
        .join("shared_prefs")
        .join(format!("{STORE_FILE}.xml"));
    for file in [file.with_extension("xml.bak"), file] {
        match std::fs::symlink_metadata(file) {
            Ok(_) => return Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("could not look for the store's file: {e}")),
        }
    }
    Ok(false)
}

/// Whether Android shows no entry at all in the store's file, which is also
/// what it shows for one it could not read.
fn store_reads_empty() -> Result<bool, String> {
    with_app(|env, app| {
        let prefs = store_preferences(env, app)?;
        let entries = env
            .call_method(&prefs, "getAll", "()Ljava/util/Map;", &[])?
            .l()?;
        env.call_method(&entries, "isEmpty", "()Z", &[])?.z()
    })
}

fn store_preferences<'a>(
    env: &mut jni::JNIEnv<'a>,
    app: &JObject,
) -> jni::errors::Result<JObject<'a>> {
    let name = env.new_string(STORE_FILE)?;
    env.call_method(
        app,
        "getSharedPreferences",
        "(Ljava/lang/String;I)Landroid/content/SharedPreferences;",
        &[JValue::Object(&name), JValue::Int(0)], // MODE_PRIVATE
    )?
    .l()
}

/// The app's own keys in the Android Keystore.
struct AndroidKeys;

impl Keys for AndroidKeys {
    /// `getKey`, as the store crate does, so both see the same thing.
    fn has(&self, alias: &str) -> Result<bool, String> {
        with_app(|env, _| {
            let keystore = load_keystore(env)?;
            let alias = env.new_string(alias)?;
            let key = env
                .call_method(
                    &keystore,
                    "getKey",
                    "(Ljava/lang/String;[C)Ljava/security/Key;",
                    &[JValue::Object(&alias), JValue::Object(&JObject::null())],
                )?
                .l()?;
            Ok(!key.is_null())
        })
    }

    fn create(&self, alias: &str) -> Result<(), String> {
        with_app(|env, _| {
            let alias = env.new_string(alias)?;
            // PURPOSE_ENCRYPT | PURPOSE_DECRYPT, like the store crate's key.
            let builder = env.new_object(
                "android/security/keystore/KeyGenParameterSpec$Builder",
                "(Ljava/lang/String;I)V",
                &[JValue::Object(&alias), JValue::Int(3)],
            )?;
            for (method, value) in [
                ("setBlockModes", "GCM"),
                ("setEncryptionPaddings", "NoPadding"),
            ] {
                let value = env.new_string(value)?;
                let values = env.new_object_array(1, "java/lang/String", &value)?;
                env.call_method(
                    &builder,
                    method,
                    "([Ljava/lang/String;)Landroid/security/keystore/KeyGenParameterSpec$Builder;",
                    &[JValue::Object(&values)],
                )?;
            }
            let spec = env
                .call_method(
                    &builder,
                    "build",
                    "()Landroid/security/keystore/KeyGenParameterSpec;",
                    &[],
                )?
                .l()?;
            let algorithm = env.new_string("AES")?;
            let provider = env.new_string(KEYSTORE_PROVIDER)?;
            let generator = env
                .call_static_method(
                    "javax/crypto/KeyGenerator",
                    "getInstance",
                    "(Ljava/lang/String;Ljava/lang/String;)Ljavax/crypto/KeyGenerator;",
                    &[JValue::Object(&algorithm), JValue::Object(&provider)],
                )?
                .l()?;
            env.call_method(
                &generator,
                "init",
                "(Ljava/security/spec/AlgorithmParameterSpec;)V",
                &[JValue::Object(&spec)],
            )?;
            env.call_method(&generator, "generateKey", "()Ljavax/crypto/SecretKey;", &[])?;
            Ok(())
        })
    }

    fn delete(&self, alias: &str) -> Result<(), String> {
        with_app(|env, _| {
            let keystore = load_keystore(env)?;
            let alias = env.new_string(alias)?;
            env.call_method(
                &keystore,
                "deleteEntry",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&alias)],
            )?;
            Ok(())
        })
    }
}

const KEYSTORE_PROVIDER: &str = "AndroidKeyStore";

fn load_keystore<'a>(env: &mut jni::JNIEnv<'a>) -> jni::errors::Result<JObject<'a>> {
    let provider = env.new_string(KEYSTORE_PROVIDER)?;
    let keystore = env
        .call_static_method(
            "java/security/KeyStore",
            "getInstance",
            "(Ljava/lang/String;)Ljava/security/KeyStore;",
            &[JValue::Object(&provider)],
        )?
        .l()?;
    env.call_method(
        &keystore,
        "load",
        "(Ljava/security/KeyStore$LoadStoreParameter;)V",
        &[JValue::Object(&JObject::null())],
    )?;
    Ok(keystore)
}

/// Write the store's file out and return whether that worked. The store
/// crate drops the `false` that `commit()` returns for a failed write, and
/// reads answer from memory, so its own read-back proves nothing.
///
/// `commit()` writes the whole file, earlier failed changes included, and
/// returns whether this write succeeded. It skips the write when nothing
/// changed (and Android 7 then returns `true` even after a failed one), so
/// each call changes a value of our own. No secret is involved.
fn store_is_on_disk() -> Result<bool, String> {
    with_app(|env, app| {
        let prefs = store_preferences(env, app)?;
        let editor = env
            .call_method(
                &prefs,
                "edit",
                "()Landroid/content/SharedPreferences$Editor;",
                &[],
            )?
            .l()?;
        let key = env.new_string(WRITE_CHECK_KEY)?;
        let value = env.new_string(uuid::Uuid::new_v4().to_string())?;
        env.call_method(
            &editor,
            "putString",
            "(Ljava/lang/String;Ljava/lang/String;)Landroid/content/SharedPreferences$Editor;",
            &[JValue::Object(&key), JValue::Object(&value)],
        )?;
        env.call_method(&editor, "commit", "()Z", &[])?.z()
    })
}

/// Run `f` with the application's `Context` (the one the store crate uses).
/// A Java exception is cleared and becomes an error without its text.
fn with_app<T>(
    f: impl FnOnce(&mut jni::JNIEnv, &JObject) -> jni::errors::Result<T>,
) -> Result<T, String> {
    let failed = |e: jni::errors::Error| format!("Android's secure storage did not answer: {e}");
    let ctx = ndk_context::android_context();
    // SAFETY: `ndk-context` holds the process's `JavaVM` pointer, valid for
    // the life of the process.
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }.map_err(failed)?;
    let mut env = vm.attach_current_thread().map_err(failed)?;
    // SAFETY: `ndk-context` keeps a global reference to this `Context`.
    let context = unsafe { JObject::from_raw(ctx.context().cast()) };
    let result = env.with_local_frame(32, |env| {
        let app = env
            .call_method(
                &context,
                "getApplicationContext",
                "()Landroid/content/Context;",
                &[],
            )?
            .l()?;
        f(env, &app)
    });
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    result.map_err(failed)
}

/// Give `rustls-platform-verifier` the JVM, the app's `Context` and its
/// class loader, which it needs before the first certificate check: on
/// Android the system trust store is only reachable through Java, by way of
/// the crate's Kotlin component (added to the Gradle build by
/// `android/app/claudette.gradle`).
///
/// The relay's HTTPS client and control socket are the only users (direct
/// pairing pins the server's certificate itself). Safe to call more than
/// once: the first call wins.
pub fn init_platform_verifier() -> Result<(), String> {
    let ctx = ndk_context::android_context();
    // SAFETY: `ndk-context` holds the process's `JavaVM` pointer, valid for
    // the life of the process.
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }
        .map_err(|e| format!("no Java VM for the certificate verifier: {e}"))?;
    let mut env = vm
        .attach_current_thread()
        .map_err(|e| format!("could not attach to the Java VM: {e}"))?;
    // SAFETY: `ndk-context` keeps a global reference to this `Context` for
    // the life of the process; the verifier takes its own global reference.
    let context = unsafe { jni::objects::JObject::from_raw(ctx.context().cast()) };
    rustls_platform_verifier::android::init_with_env(&mut env, context)
        .map_err(|e| format!("could not set up the certificate verifier: {e}"))
}
