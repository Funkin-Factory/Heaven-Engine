use crate::ui::SoundTrayState;

#[test]
fn the_volume_tray_hides_at_any_volume() {
    for (volume, muted) in [(0.5, false), (0.0, false), (0.5, true)] {
        let mut tray = SoundTrayState::default();
        tray.volume = volume;
        tray.muted = muted;
        let run = |tray: &mut SoundTrayState, seconds: usize| {
            for _ in 0..seconds * 60 {
                tray.advance(1.0 / 60.0);
            }
        };
        tray.show_tray();
        tray.advance(1.0 / 60.0);
        assert!(tray.is_visible());
        run(&mut tray, 4);
        assert!(!tray.is_visible(), "volume {volume}, muted {muted}");
        // It stays away until the volume changes again.
        run(&mut tray, 4);
        assert!(!tray.is_visible(), "volume {volume}, muted {muted}");
        tray.show_tray();
        assert!(tray.is_visible());
    }
}
