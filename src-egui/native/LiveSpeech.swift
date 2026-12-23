// Live composer dictation for `claudette-egui` (`backend/voice/macos.rs`):
// `AVAudioEngine` microphone capture streamed into an `SFSpeechRecognizer`
// buffer request, with partial transcripts pushed to a Rust callback.
//
// Privacy contract:
// `claudette_egui_speech_status` only *reads* the authorization state;
// `claudette_egui_speech_prepare` and the local equivalent can prompt,
// and Rust calls them only from the mic-click path and "Set up permissions".

import AVFoundation
import Darwin
import Foundation
import Speech

private let statusReady: Int32 = 0
private let statusNeedsPermission: Int32 = 1
private let statusUnavailable: Int32 = 2

private let eventPartial: Int32 = 0
private let eventFinal: Int32 = 1
private let eventError: Int32 = 2

/// `(context, kind, utf8 text)`. Called with `eventPartial` any number of
/// times, then exactly once with `eventFinal` or `eventError`, after which
/// the context is never used again (Rust frees it on that call).
public typealias ClaudetteSpeechCallback = @convention(c) (
    UnsafeMutableRawPointer?, Int32, UnsafePointer<CChar>?
) -> Void

/// `(context, level)`: linear RMS of about 33 ms of input, 0 to 1. Never
/// called after the terminal event.
public typealias ClaudetteLevelCallback = @convention(c) (UnsafeMutableRawPointer?, Float) -> Void

/// The levels of one tap buffer, mixed to mono. macOS may deliver 100 ms at
/// once, which would hide the shape of speech as a single value.
private func inputLevels(_ buffer: AVAudioPCMBuffer, _ emit: (Float) -> Void) {
    let count = Int(buffer.frameLength)
    let channels = Int(buffer.format.channelCount)
    guard let input = buffer.floatChannelData, count > 0, channels > 0 else { return }
    let interleaved = buffer.format.isInterleaved
    let window = max(1, buffer.format.sampleRate * 0.033)
    let parts = min(count, max(1, Int((Double(count) / window).rounded())))
    for part in 0..<parts {
        let range = (part * count / parts)..<((part + 1) * count / parts)
        var sum: Float = 0
        for i in range {
            var value: Float = 0
            for c in 0..<channels {
                value += interleaved ? input[0][i * channels + c] : input[c][i]
            }
            value /= Float(channels)
            sum += value * value
        }
        emit(min((sum / Float(range.count)).squareRoot(), 1))
    }
}

@_cdecl("claudette_egui_speech_status")
public func claudette_egui_speech_status(
    _ message: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Int32 {
    let (code, text) = speechStatus(prepare: false)
    message?.pointee = strdup(text)
    return code
}

@_cdecl("claudette_egui_speech_prepare")
public func claudette_egui_speech_prepare(
    _ message: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Int32 {
    let (code, text) = speechStatus(prepare: true)
    message?.pointee = strdup(text)
    return code
}

@_cdecl("claudette_egui_speech_free_string")
public func claudette_egui_speech_free_string(_ pointer: UnsafeMutablePointer<CChar>?) {
    if let pointer {
        free(pointer)
    }
}

private let lifecycleLock = NSLock()
private let sessionLock = NSLock()
private var activeSession: LiveSession?

/// Start live dictation. Returns `statusReady` on success; otherwise writes a
/// message and never calls `callback`.
@_cdecl("claudette_egui_speech_start")
public func claudette_egui_speech_start(
    _ context: UnsafeMutableRawPointer?,
    _ callback: ClaudetteSpeechCallback?,
    _ level: ClaudetteLevelCallback?,
    _ message: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Int32 {
    guard let callback, let level else {
        message?.pointee = strdup("Missing dictation callback.")
        return statusUnavailable
    }
    lifecycleLock.lock()
    defer { lifecycleLock.unlock() }

    sessionLock.lock()
    let previous = activeSession
    activeSession = nil
    sessionLock.unlock()
    previous?.cancel()

    let session = LiveSession(context: context, callback: callback, level: level)
    if let failure = session.start() {
        session.abandon()
        message?.pointee = strdup(failure)
        return statusUnavailable
    }
    sessionLock.lock()
    let superseded = activeSession
    activeSession = session
    sessionLock.unlock()
    superseded?.cancel()
    return statusReady
}

/// Stop capturing and let the recognizer deliver its final transcript.
@_cdecl("claudette_egui_speech_stop")
public func claudette_egui_speech_stop() {
    lifecycleLock.lock()
    sessionLock.lock()
    let session = activeSession
    sessionLock.unlock()
    lifecycleLock.unlock()
    session?.finish()
}

private final class LiveSession {
    private let context: UnsafeMutableRawPointer?
    private let callback: ClaudetteSpeechCallback
    private let level: ClaudetteLevelCallback
    private let lock = NSLock()
    private var done = false
    private var stopping = false
    private var audioStopped = false
    private var lastText = ""
    private let audioEngine = AVAudioEngine()
    private let request = SFSpeechAudioBufferRecognitionRequest()
    private var recognizer: SFSpeechRecognizer?
    private var task: SFSpeechRecognitionTask?

    init(
        context: UnsafeMutableRawPointer?, callback: @escaping ClaudetteSpeechCallback,
        level: @escaping ClaudetteLevelCallback
    ) {
        self.context = context
        self.callback = callback
        self.level = level
    }

    /// The start failed: Rust frees the context, so nothing may use it again.
    func abandon() {
        lock.lock()
        done = true
        lock.unlock()
    }

    private func report(_ buffer: AVAudioPCMBuffer) {
        inputLevels(buffer) { value in
            lock.lock()
            defer { lock.unlock() }
            guard !done, !stopping else { return }
            level(context, value)
        }
    }

    func start() -> String? {
        guard let recognizer = SFSpeechRecognizer(locale: Locale.current) ?? SFSpeechRecognizer()
        else {
            return "Apple Speech does not support the current locale."
        }
        guard recognizer.isAvailable else {
            return "Apple Speech recognition is not currently available."
        }
        self.recognizer = recognizer
        request.shouldReportPartialResults = true

        let input = audioEngine.inputNode
        let format = input.outputFormat(forBus: 0)
        guard format.sampleRate > 0, format.channelCount > 0 else {
            return "No microphone input is available."
        }
        let request = self.request
        input.installTap(onBus: 0, bufferSize: 1024, format: format) { [weak self] buffer, _ in
            request.append(buffer)
            self?.report(buffer)
        }
        audioEngine.prepare()
        do {
            try audioEngine.start()
        } catch {
            input.removeTap(onBus: 0)
            return "Could not start the microphone: \(error.localizedDescription)"
        }
        // Strong capture: the session must outlive `activeSession` until its
        // terminal event, or the final transcript would never arrive.
        let newTask = recognizer.recognitionTask(with: request) { result, error in
            self.handle(result, error)
        }
        lock.lock()
        let alreadyDone = done
        if !alreadyDone {
            task = newTask
        }
        lock.unlock()
        if alreadyDone {
            newTask.cancel()
        }
        return nil
    }

    /// User stop: end the audio, then wait (bounded) for the final result.
    func finish() {
        lock.lock()
        let already = stopping || done
        stopping = true
        lock.unlock()
        if already {
            return
        }
        stopAudio()
        DispatchQueue.global().asyncAfter(deadline: .now() + 3) {
            self.terminal(eventFinal, self.currentText())
        }
    }

    /// Superseded by a new session: commit what was heard and tear down.
    func cancel() {
        lock.lock()
        stopping = true
        lock.unlock()
        terminal(eventFinal, currentText())
    }

    private func currentText() -> String {
        lock.lock()
        defer { lock.unlock() }
        return lastText
    }

    private func handle(_ result: SFSpeechRecognitionResult?, _ error: Error?) {
        if let result {
            let text = result.bestTranscription.formattedString
            if result.isFinal {
                terminal(eventFinal, text)
                return
            }
            partial(text)
        }
        if let error {
            lock.lock()
            let wasStopping = stopping
            let text = lastText
            lock.unlock()
            // Errors after a stop (cancellation, "no speech") end the session
            // with whatever was heard rather than discarding it.
            if wasStopping || !text.isEmpty {
                terminal(eventFinal, text)
            } else {
                terminal(eventError, friendlyMessage(error))
            }
        }
    }

    private func partial(_ text: String) {
        lock.lock()
        defer { lock.unlock() }
        guard !done else { return }
        lastText = text
        text.withCString { callback(context, eventPartial, $0) }
    }

    private func terminal(_ kind: Int32, _ text: String) {
        lock.lock()
        guard !done else {
            lock.unlock()
            return
        }
        done = true
        let taskToCancel = task
        task = nil
        text.withCString { callback(context, kind, $0) }
        lock.unlock()
        stopAudio()
        taskToCancel?.cancel()
        sessionLock.lock()
        if activeSession === self {
            activeSession = nil
        }
        sessionLock.unlock()
    }

    private func stopAudio() {
        lock.lock()
        let already = audioStopped
        audioStopped = true
        lock.unlock()
        if already {
            return
        }
        if audioEngine.isRunning {
            audioEngine.stop()
        }
        audioEngine.inputNode.removeTap(onBus: 0)
        request.endAudio()
    }
}

private func speechStatus(prepare: Bool, microphoneOnly: Bool = false) -> (Int32, String) {
    // A binary without the usage strings is killed by TCC the moment it asks,
    // so report it instead of prompting. `build.rs` embeds them in
    // `__TEXT,__info_plist`, which `Bundle.main` reads for a bare executable.
    let info = Bundle.main.infoDictionary ?? [:]
    for key in ["NSMicrophoneUsageDescription", "NSSpeechRecognitionUsageDescription"] {
        let value = (info[key] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if value.isEmpty {
            return (
                statusUnavailable,
                "This build is missing \(key), so macOS cannot show the privacy prompt. Rebuild claudette-egui."
            )
        }
    }

    let microphone = microphoneAuthorization(prepare: prepare)
    if microphone != .authorized {
        if microphone == .notDetermined {
            return (statusNeedsPermission, "Needs Microphone permission")
        }
        return (
            statusUnavailable,
            "Microphone access is off. Allow it in System Settings > Privacy & Security > Microphone."
        )
    }

    if microphoneOnly { return (statusReady, "Ready for local recording") }
    let speech = speechAuthorization(prepare: prepare)
    if speech != .authorized {
        if speech == .notDetermined {
            return (statusNeedsPermission, "Needs Speech Recognition permission")
        }
        return (
            statusUnavailable,
            "Speech Recognition is off. Allow it in System Settings > Privacy & Security > Speech Recognition."
        )
    }
    return (statusReady, "Ready via Apple Speech")
}

private func microphoneAuthorization(prepare: Bool) -> AVAuthorizationStatus {
    let current = AVCaptureDevice.authorizationStatus(for: .audio)
    guard prepare, current == .notDetermined else {
        return current
    }
    let semaphore = DispatchSemaphore(value: 0)
    AVCaptureDevice.requestAccess(for: .audio) { _ in
        semaphore.signal()
    }
    semaphore.wait()
    return AVCaptureDevice.authorizationStatus(for: .audio)
}

private func speechAuthorization(prepare: Bool) -> SFSpeechRecognizerAuthorizationStatus {
    let current = SFSpeechRecognizer.authorizationStatus()
    guard prepare, current == .notDetermined else {
        return current
    }
    let semaphore = DispatchSemaphore(value: 0)
    SFSpeechRecognizer.requestAuthorization { _ in
        semaphore.signal()
    }
    semaphore.wait()
    return SFSpeechRecognizer.authorizationStatus()
}

private func friendlyMessage(_ error: Error) -> String {
    let nsError = error as NSError
    if nsError.domain == "kAFAssistantErrorDomain" {
        switch nsError.code {
        case 1110:
            return "No speech detected. Try again closer to the microphone."
        case 1101, 1107:
            return "Speech recognition was interrupted. Try again."
        default:
            break
        }
    }
    return error.localizedDescription
}


// The local model shares the mic permission gate, but never creates a speech
// recognizer. These calls only originate from the Rust SpeechEngine contract.
@_cdecl("claudette_egui_local_status")
public func claudette_egui_local_status(
    _ message: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Int32 {
    let (code, text) = speechStatus(prepare: false, microphoneOnly: true)
    message?.pointee = strdup(text)
    return code
}

@_cdecl("claudette_egui_local_prepare")
public func claudette_egui_local_prepare(
    _ message: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Int32 {
    let (code, text) = speechStatus(prepare: true, microphoneOnly: true)
    message?.pointee = strdup(text)
    return code
}

public typealias ClaudettePcmReceiver = @convention(c) (
    UnsafeMutableRawPointer?, UnsafePointer<Float>?, Int, UInt32
) -> Void

// Bounded mono audio, owned only while the microphone is live. There is no
// temporary recording on disk. The stop call hands it to Rust synchronously.
private final class OfflineCapture {
    private let audio = AVAudioEngine()
    private let lock = NSLock()
    private var samples = [Float]()
    private var rate: UInt32 = 0
    private var failure: String?

    func start(_ level: @escaping @convention(c) (Float) -> Void) -> String? {
        guard AVCaptureDevice.authorizationStatus(for: .audio) == .authorized else {
            return "Click the microphone to authorize recording."
        }
        let input = audio.inputNode
        let format = input.outputFormat(forBus: 0)
        guard (8000...192000).contains(format.sampleRate), format.channelCount > 0,
              format.commonFormat == .pcmFormatFloat32 else {
            return "No supported microphone input is available."
        }
        rate = UInt32(format.sampleRate.rounded())
        input.installTap(onBus: 0, bufferSize: 2048, format: format) { [weak self] buffer, _ in
            self?.append(buffer)
            inputLevels(buffer) { level($0) }
        }
        audio.prepare()
        do { try audio.start() }
        catch {
            input.removeTap(onBus: 0)
            return "Could not start the microphone: \(error.localizedDescription)"
        }
        return nil
    }

    private func append(_ buffer: AVAudioPCMBuffer) {
        lock.lock()
        defer { lock.unlock() }
        guard failure == nil else { return }
        let count = Int(buffer.frameLength)
        let channels = Int(buffer.format.channelCount)
        guard channels > 0, let input = buffer.floatChannelData,
              buffer.format.sampleRate.rounded() == Double(rate) else {
            failure = "The microphone format changed. Start dictation again."
            return
        }
        guard samples.count + count <= 24 * 1024 * 1024 else {
            failure = "This recording is too long. Try a shorter dictation."
            return
        }
        if channels == 1 {
            samples.append(contentsOf: UnsafeBufferPointer(start: input[0], count: count))
            return
        }
        let interleaved = buffer.format.isInterleaved
        for i in 0..<count {
            var value: Float = 0
            for c in 0..<channels {
                value += interleaved ? input[0][i * channels + c] : input[c][i]
            }
            samples.append(value / Float(channels))
        }
    }

    func stop(_ context: UnsafeMutableRawPointer?, _ receive: ClaudettePcmReceiver?) -> String? {
        audio.inputNode.removeTap(onBus: 0)
        audio.stop()
        lock.lock()
        defer { lock.unlock() }
        if let failure { return failure }
        if samples.isEmpty { return "No microphone audio was recorded." }
        samples.withUnsafeBufferPointer { pcm in
            receive?(context, pcm.baseAddress, pcm.count, rate)
        }
        return nil
    }
}

private var offlineCapture: OfflineCapture?

@_cdecl("claudette_egui_local_start")
public func claudette_egui_local_start(
    _ level: @escaping @convention(c) (Float) -> Void
) -> UnsafeMutablePointer<CChar>? {
    lifecycleLock.lock()
    defer { lifecycleLock.unlock() }
    guard offlineCapture == nil else { return strdup("The microphone is in use.") }
    let next = OfflineCapture()
    if let message = next.start(level) { return strdup(message) }
    offlineCapture = next
    return nil
}

@_cdecl("claudette_egui_local_stop")
public func claudette_egui_local_stop(
    _ context: UnsafeMutableRawPointer?, _ receive: ClaudettePcmReceiver?
) -> UnsafeMutablePointer<CChar>? {
    lifecycleLock.lock()
    defer { lifecycleLock.unlock() }
    let capture = offlineCapture
    offlineCapture = nil
    if let message = capture?.stop(context, receive) { return strdup(message) }
    return nil
}
