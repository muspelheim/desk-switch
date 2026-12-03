use super::{super::Action, *};

#[test]
fn launch_and_explicit_tray_open_use_separate_persisted_preferences() {
    let profile = std::env::temp_dir().join(format!(
        "desk-switch-splash-preferences-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&profile).unwrap();
    let ctx = egui::Context::default();
    let system_allows_splash = Splash::new(&ctx).is_some();
    for (launch, from_tray, reduced_motion) in [
        (true, false, false),
        (false, true, false),
        (false, false, false),
        (true, true, false),
        (true, true, true),
    ] {
        Preferences {
            show_splash_on_launch: launch,
            show_splash_from_tray: from_tray,
            reduced_motion,
            ..Default::default()
        }
        .save(&profile)
        .unwrap();
        let start = || Desktop::new(ctx.clone(), profile.clone(), LaunchMode::Capture);
        let app = HostedDesktop::with_desktop(&ctx, start(), true);
        assert_eq!(
            app.splash.is_some(),
            launch && !reduced_motion && system_allows_splash
        );

        let mut app = HostedDesktop::with_desktop(&ctx, start(), false);
        assert!(app.splash.is_none());
        app.desktop.hidden = true;
        app.desktop.action(Action::Show, &ctx);
        app.update_splash(&ctx);
        assert!(app.splash.is_none());

        app.desktop.action(Action::OpenFromTray, &ctx);
        app.update_splash(&ctx);
        assert!(
            app.splash.is_none(),
            "focusing the already open window should not replay its splash"
        );

        app.desktop.hidden = true;
        app.desktop.action(Action::OpenFromTray, &ctx);
        app.update_splash(&ctx);
        assert_eq!(
            app.splash.is_some(),
            from_tray && !reduced_motion && system_allows_splash
        );
        assert!(!app.desktop.hidden);
        assert!(!app.desktop.tray_splash_pending);
    }

    std::fs::remove_file(profile.join("desktop.toml")).unwrap();
    std::fs::remove_dir(profile).unwrap();
}

#[test]
fn opening_a_minimized_window_waits_until_it_can_draw_the_splash() {
    let ctx = egui::Context::default();
    let path = std::env::temp_dir().join("desk-switch-minimized-splash-fixture");
    let desktop = Desktop::new(ctx.clone(), path, LaunchMode::Capture);
    let mut app = HostedDesktop::with_desktop(&ctx, desktop, false);
    app.desktop.prefs.show_splash_from_tray = true;
    let input = |minimized| {
        let mut info = egui::RawInput::default();
        info.viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .minimized = Some(minimized);
        info
    };
    let _ = ctx.run_ui(input(true), |ui| {
        app.desktop.action(Action::OpenFromTray, ui.ctx());
        app.update_splash(ui.ctx());
        assert!(app.splash.is_none());
        assert!(app.desktop.tray_splash_pending);
    });
    let _ = ctx.run_ui(input(false), |ui| {
        app.update_splash(ui.ctx());
        assert!(!app.desktop.tray_splash_pending);
    });
}
