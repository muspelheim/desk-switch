use super::{BTreeMap, Data, Kind, Path, Spec, Task, Worker, egui, equivalent};
use crate::gui::group_data::{plan::desired, task::SessionEffect};

fn input_session_fixture(spec: Spec) -> Task {
    let ctx = egui::Context::default();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/qa-input-session");
    // This child only prints the test harness's help and exits.
    let worker = Worker::start(Kind::Input, &["--help".into()], &root, &ctx).unwrap();
    let mut task = Task::new(spec, worker, None, 0);
    task.switched = true;
    task.was_remote = true;
    task
}

#[test]
fn input_recovery_keeps_the_target_and_rearms_only_after_authentication() {
    use crate::lifecycle::{InputSession, RecoveryReason};
    let mut state = crate::group::model::tests::fixture(2);
    let source = state.plan().input.unwrap();
    let target = state
        .members
        .keys()
        .find(|key| *key != &source)
        .unwrap()
        .clone();
    state.activate(&source, &target, None).unwrap();
    let spec = desired(&state, &source, &[], true).unwrap()["input"].clone();
    let mut task = input_session_fixture(spec);
    for reason in [
        RecoveryReason::ConnectionLost,
        RecoveryReason::HeartbeatTimeout,
        RecoveryReason::LeaseExpired,
        RecoveryReason::InputOverflow,
        RecoveryReason::ControlOverflow,
        RecoveryReason::SwitchFailed,
    ] {
        task.worker.input_authenticated = false;
        assert_eq!(
            task.input_session(InputSession::Recovery(reason)),
            SessionEffect::Recovering
        );
        assert!(!task.switched && !task.was_remote && task.switch_failed);
        assert!(task.manual_return.is_none() && task.spec.desired_remote);
        assert_eq!(task.spec.peer, target);
        task.worker.input_authenticated = true;
        assert_eq!(
            task.input_session(InputSession::Authenticated),
            SessionEffect::Recovered
        );
        assert!(!task.switch_failed && !task.switched);
    }
    task.worker.force_stop();
}

#[test]
fn emergency_return_survives_reauthentication_and_auto_restore_but_accepts_new_user_intent() {
    use crate::lifecycle::{InputSession, RecoveryReason};
    let mut state = crate::group::model::tests::fixture(2);
    let source = state.plan().input.unwrap();
    let target = state
        .members
        .keys()
        .find(|key| *key != &source)
        .unwrap()
        .clone();
    state.activate(&source, &target, None).unwrap();
    let request = state.input_request;
    let spec = desired(&state, &source, &[], true).unwrap()["input"].clone();
    let mut task = input_session_fixture(spec);
    assert_eq!(
        task.input_session(InputSession::Recovery(RecoveryReason::EmergencyKey)),
        SessionEffect::ManualReturn(request)
    );
    task.worker.input_authenticated = true;
    assert_eq!(
        task.input_session(InputSession::Authenticated),
        SessionEffect::None
    );
    assert_eq!(task.manual_return, Some(request));
    assert!(task.switch_failed);
    state.members.get_mut(&target).unwrap().online = false;
    state.reconcile_input();
    state.members.get_mut(&target).unwrap().online = true;
    state.reconcile_input();
    assert_eq!(state.input_request, request);
    let automatic = desired(&state, &source, &[], true).unwrap()["input"].clone();
    assert!(automatic.generation > task.spec.generation);
    task.reconcile_intent(&automatic);
    assert_eq!(task.manual_return, Some(request));
    assert!(task.switch_failed);

    // A deliberate retry of the same server-side target is a new request,
    // even though no physical monitor command is needed.
    state.activate(&source, &target, None).unwrap();
    let explicit = desired(&state, &source, &[], true).unwrap()["input"].clone();
    assert!(explicit.input_request > request);
    task.reconcile_intent(&explicit);
    assert!(task.manual_return.is_none() && !task.switch_failed);
    assert!(state.monitor_command.is_none());
    task.worker.force_stop();
}

#[test]
fn moving_physical_input_reverses_roles_and_discards_the_old_hosts_queued_recovery() {
    use crate::lifecycle::InputStatus;
    let mut state = crate::group::model::tests::fixture(2);
    let windows = state.plan().input.unwrap();
    let ubuntu = state
        .members
        .keys()
        .find(|key| *key != &windows)
        .unwrap()
        .clone();
    state.active_input = Some(ubuntu.clone());
    let old_host = desired(&state, &windows, &[], true).unwrap()["input"].clone();
    assert!(old_host.input_host() && old_host.desired_remote);

    let removed = state.members.get_mut(&windows).unwrap();
    let keyboards = std::mem::take(&mut removed.node.devices.keyboards);
    let mice = std::mem::take(&mut removed.node.devices.mice);
    removed.node.hardware.keyboard = false;
    removed.node.hardware.mouse = false;
    assert!(
        !desired(&state, &windows, &[], true)
            .unwrap()
            .contains_key("input")
    );
    let attached = state.members.get_mut(&ubuntu).unwrap();
    attached.node.devices.keyboards = keyboards;
    attached.node.devices.mice = mice;
    attached.node.hardware.keyboard = true;
    attached.node.hardware.mouse = true;
    let receiver = desired(&state, &windows, &[], true).unwrap()["input"].clone();
    let host = desired(&state, &ubuntu, &[], true).unwrap()["input"].clone();
    assert!(!receiver.input_host());
    assert_eq!(receiver.peer, ubuntu);
    assert!(host.input_host() && !host.desired_remote && !host.activate);
    assert_eq!(host.peer, windows);
    assert!(!equivalent(&old_host, &receiver));

    // The fixture child only prints the test harness's help. It never
    // enters the application's native input/audio/monitor code.
    let ctx = egui::Context::default();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/qa-retired-input");
    let mut worker = Worker::start(Kind::Input, &["--help".into()], &root, &ctx).unwrap();
    worker.input_status = Some(InputStatus::Here);
    worker.cycle_input = true;
    worker.cycle_input_position = Some(12_345);
    worker.new_switch_error = Some("The superseded host restored its local input".into());
    let mut task = Task::new(old_host, worker, None, 0);
    task.switched = true;
    task.was_remote = true;
    let mut data = Data::default();
    data.tasks.insert("input".into(), task);
    // During unplug there is no source. This must release the capture and
    // ignore its already queued recovery before the new host is started.
    data.tick(BTreeMap::new(), &root, &ctx);
    assert!(!data.returned && !data.cycle);
    assert!(data.input.is_none() && data.error.is_none());
    assert!(data.tasks.values().all(|task| task.worker.stopping));
    data.force_stop();
}
