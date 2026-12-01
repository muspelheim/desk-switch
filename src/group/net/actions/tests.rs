use super::{UpdateReceipts, workspace};

#[test]
fn update_receipts_require_the_original_destination_and_exact_message() {
    let mut receipts = UpdateReceipts::default();
    let message = workspace::update::Message::Handoff(42);
    receipts.remember("destination".into(), message.clone());
    receipts.remember("destination".into(), message.clone());
    assert_eq!(receipts.0.len(), 1);
    assert!(!receipts.confirm("another PC", &message));
    assert!(!receipts.confirm("destination", &workspace::update::Message::Commit(42)));
    assert!(receipts.confirm("destination", &message));
    assert!(!receipts.confirm("destination", &message));
    for id in 1..=128 {
        receipts.remember(
            "destination".into(),
            workspace::update::Message::Handoff(id),
        );
    }
    assert!(
        receipts
            .permit("destination", &workspace::update::Message::Handoff(129))
            .is_err()
    );
    assert!(
        receipts
            .permit("destination", &workspace::update::Message::Handoff(1))
            .is_ok()
    );
    receipts.closed("destination", "controller");
    assert!(receipts.0.is_empty());
}
