//! The rules for which of {fences, real desktop icons} are visible. Pure state, no Windows calls, so the exact
//! sequences exercised by the live desktop test can be checked here in microseconds.

use crate::config::DoubleClickMode;

#[derive(Clone, Copy, Debug)]
pub struct DesktopModel {
    pub fences_visible: bool,
    /// While the fences are hidden: also hide the real icons (a "clean desktop"). Always false when fences show.
    pub clean_desktop: bool,
}

impl Default for DesktopModel {
    fn default() -> Self {
        DesktopModel { fences_visible: true, clean_desktop: false }
    }
}

impl DesktopModel {
    /// Should the real desktop icons be hidden right now? With the fences showing that is the saved
    /// "Hide desktop icons" setting; while they are away the icons come back unless a clean desktop was asked for.
    pub fn icons_hidden(&self, hide_icons_setting: bool) -> bool {
        if self.fences_visible {
            hide_icons_setting
        } else {
            self.clean_desktop
        }
    }

    /// Hide or show the fences. `also_hide_icons` only matters when this hides them; showing always clears it.
    pub fn toggle_fences(&mut self, also_hide_icons: bool) {
        self.fences_visible = !self.fences_visible;
        self.clean_desktop = !self.fences_visible && also_hide_icons;
    }

    /// Flip the real icons without touching the fences. With the fences showing this flips the saved setting
    /// (so it persists, like the tray checkbox); with them hidden it flips the temporary clean-desktop state.
    /// Returns true when the saved setting changed and needs saving.
    pub fn toggle_icons_only(&mut self, hide_icons_setting: &mut bool) -> bool {
        if self.fences_visible {
            *hide_icons_setting = !*hide_icons_setting;
            true
        } else {
            self.clean_desktop = !self.clean_desktop;
            false
        }
    }

    /// A double-click landed on empty desktop. Shift always means "icons only". Returns true when the saved
    /// setting changed.
    pub fn on_double_click(&mut self, shift: bool, mode: DoubleClickMode, hide_icons_setting: &mut bool) -> bool {
        if mode == DoubleClickMode::Off {
            return false;
        }
        if shift {
            return self.toggle_icons_only(hide_icons_setting);
        }
        match mode {
            DoubleClickMode::Fences => {
                self.toggle_fences(false);
                false
            }
            DoubleClickMode::Icons => self.toggle_icons_only(hide_icons_setting),
            DoubleClickMode::Both => {
                self.toggle_fences(true);
                false
            }
            DoubleClickMode::Off => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy)]
    enum Click {
        Plain,
        Shift,
    }
    use Click::*;

    /// Runs a gesture sequence and checks (fences visible, icons visible) after each step. Same tables as
    /// tools/desktop-toggle-test.ps1 uses against the real desktop.
    fn run(mode: DoubleClickMode, steps: &[(Click, bool, bool)]) {
        let mut m = DesktopModel::default();
        let mut hide = false;
        assert!(m.fences_visible && !m.icons_hidden(hide), "starts with both visible");
        for (i, (click, want_fences, want_icons)) in steps.iter().enumerate() {
            m.on_double_click(matches!(click, Shift), mode, &mut hide);
            assert_eq!(m.fences_visible, *want_fences, "{mode:?} step {i}: fences");
            assert_eq!(!m.icons_hidden(hide), *want_icons, "{mode:?} step {i}: icons visible");
        }
    }

    #[test]
    fn fences_mode() {
        run(
            DoubleClickMode::Fences,
            &[(Shift, true, false), (Shift, true, true), (Plain, false, true), (Shift, false, false), (Shift, false, true), (Plain, true, true)],
        );
    }

    #[test]
    fn icons_mode() {
        run(DoubleClickMode::Icons, &[(Plain, true, false), (Plain, true, true), (Shift, true, false), (Shift, true, true)]);
    }

    #[test]
    fn both_mode() {
        run(
            DoubleClickMode::Both,
            &[(Plain, false, false), (Plain, true, true), (Shift, true, false), (Plain, false, false), (Plain, true, false), (Shift, true, true)],
        );
    }

    #[test]
    fn off_mode_does_nothing_even_with_shift() {
        run(DoubleClickMode::Off, &[(Plain, true, true), (Shift, true, true)]);
    }

    #[test]
    fn saved_setting_changes_only_when_fences_are_showing() {
        let mut m = DesktopModel::default();
        let mut hide = false;
        assert!(m.toggle_icons_only(&mut hide) && hide, "fences visible -> persisted");
        m.toggle_fences(false);
        let before = hide;
        assert!(!m.toggle_icons_only(&mut hide), "fences hidden -> temporary only");
        assert_eq!(hide, before);
    }

    #[test]
    fn showing_fences_always_clears_the_clean_desktop() {
        let mut m = DesktopModel::default();
        m.toggle_fences(true);
        assert!(m.clean_desktop);
        m.toggle_fences(true); // showing again, even though the flag says "also hide icons"
        assert!(!m.clean_desktop && m.fences_visible);
    }

    #[test]
    fn tray_style_toggle_never_hides_real_icons_itself() {
        let mut m = DesktopModel::default();
        m.toggle_fences(false);
        assert!(!m.icons_hidden(true), "hide-icons setting is suspended while the fences are away");
        m.toggle_fences(false);
        assert!(m.icons_hidden(true), "and comes back with the fences");
    }
}
