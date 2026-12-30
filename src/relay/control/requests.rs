//! Enrolment requests waiting for the user. The relay delivers them, so
//! it must not be able to change one between the user's fingerprint
//! comparison and their click: a request is identified by its enrolment
//! id *and* the device key the user saw, and a re-push of a known id with
//! a different device is refused, never swapped in.

use uuid::Uuid;

use super::error::{RelayUiError, code};
use crate::relay::encoding::b64;
use crate::relay::enrol::PendingEnrolment;

/// A reviewed request and the ticket it was made with (`None` for a
/// sign-in request).
#[derive(Debug, Clone)]
pub(super) struct Request {
    pub pending: PendingEnrolment,
    pub ticket_id: Option<Uuid>,
}

/// The same device asking: key, binding and what the user is shown.
fn same_device(a: &PendingEnrolment, b: &PendingEnrolment) -> bool {
    a.device_id == b.device_id
        && a.x25519_pub == b.x25519_pub
        && a.binding_sig == b.binding_sig
        && a.kind == b.kind
        && a.name == b.name
        && a.device_fingerprint == b.device_fingerprint
        && a.account_fingerprint == b.account_fingerprint
}

/// Add a reviewed request. A repeat of a known id for the same device
/// refreshes it; a known id for another device withdraws the request and
/// is an error, so the user can't approve something they did not compare.
pub(super) fn add(requests: &mut Vec<Request>, request: Request) -> Result<(), RelayUiError> {
    let id = request.pending.enrolment_id;
    match requests.iter().position(|r| r.pending.enrolment_id == id) {
        None => {
            requests.push(request);
            Ok(())
        }
        Some(i) if same_device(&requests[i].pending, &request.pending) => {
            requests[i] = request;
            Ok(())
        }
        Some(i) => {
            requests.remove(i);
            Err(RelayUiError::new(
                code::REQUEST_CHANGED,
                "the relay changed an enrolment request after it was shown, so it was withdrawn",
            ))
        }
    }
}

/// Take the request the user answered: `enrolment_id` and the device id
/// shown on screen must both match. A mismatch leaves it in place.
pub(super) fn take(
    requests: &mut Vec<Request>,
    enrolment_id: &str,
    device_id: &str,
) -> Result<Request, RelayUiError> {
    let idx = requests
        .iter()
        .position(|r| r.pending.enrolment_id.to_string() == enrolment_id)
        .ok_or_else(|| {
            RelayUiError::new(code::UNKNOWN_REQUEST, "that enrolment request is gone")
        })?;
    if b64(&requests[idx].pending.device_id) != device_id {
        return Err(RelayUiError::new(
            code::REQUEST_CHANGED,
            "that enrolment request no longer matches the device you compared",
        ));
    }
    Ok(requests.remove(idx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relay::device_log::DeviceKind;

    fn pending(id: Uuid, device: u8, name: &str) -> PendingEnrolment {
        PendingEnrolment {
            enrolment_id: id,
            device_id: [device; 32],
            x25519_pub: [device; 32],
            binding_sig: [device; 64],
            kind: DeviceKind::Desktop,
            name: name.into(),
            device_fingerprint: format!("fp-{device}"),
            account_fingerprint: "acct".into(),
        }
    }

    fn req(p: PendingEnrolment) -> Request {
        Request {
            pending: p,
            ticket_id: None,
        }
    }

    #[test]
    fn a_repush_for_the_same_device_refreshes_it() {
        let id = Uuid::new_v4();
        let mut list = Vec::new();
        add(&mut list, req(pending(id, 1, "Laptop"))).unwrap();
        add(&mut list, req(pending(id, 1, "Laptop"))).unwrap();
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn a_repush_with_another_device_is_refused_and_withdrawn() {
        let id = Uuid::new_v4();
        let mut list = Vec::new();
        add(&mut list, req(pending(id, 1, "Laptop"))).unwrap();
        let err = add(&mut list, req(pending(id, 2, "Laptop"))).unwrap_err();
        assert_eq!(err.code, code::REQUEST_CHANGED);
        assert!(list.is_empty(), "neither version may be approved");
        // Same key, another name shown: also a change.
        add(&mut list, req(pending(id, 1, "Laptop"))).unwrap();
        assert!(add(&mut list, req(pending(id, 1, "Studio"))).is_err());
    }

    #[test]
    fn taking_needs_the_device_the_user_saw() {
        let id = Uuid::new_v4();
        let mut list = Vec::new();
        add(&mut list, req(pending(id, 1, "Laptop"))).unwrap();
        let err = take(&mut list, &id.to_string(), &b64(&[2; 32])).unwrap_err();
        assert_eq!(err.code, code::REQUEST_CHANGED);
        assert_eq!(list.len(), 1, "a mismatch leaves the request");
        let err = take(&mut list, &Uuid::new_v4().to_string(), &b64(&[1; 32])).unwrap_err();
        assert_eq!(err.code, code::UNKNOWN_REQUEST);
        let r = take(&mut list, &id.to_string(), &b64(&[1; 32])).unwrap();
        assert_eq!(r.pending.device_id, [1; 32]);
        assert!(list.is_empty());
    }
}
