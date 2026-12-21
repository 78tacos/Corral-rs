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
    /// Should the real desktop icons be hidden right now? Hiding or showing the fences never changes this on its
    /// own: it is the saved "Hide desktop icons" setting, plus the temporary clean-desktop state.
    pub fn icons_hidden(&self, hide_icons_setting: bool) -> bool {
        hide_icons_setting || self.clean_desktop
    }

    /// Hide or show the fences. `also_hide_icons` only matters when this hides them; showing always clears it.
    pub fn toggle_fences(&mut self, also_hide_icons: bool) {
        self.fences_visible = !self.fences_visible;
        self.clean_desktop = !self.fences_visible && also_hide_icons;
    }

    /// Flip the real icons without touching the fences. Always flips and saves the "Hide desktop icons" setting\r\n    /// (and ends any temporary clean desktop). Returns true when the saved setting changed and needs saving.\r\n    pub fn toggle_icons_only(&mut self, hide_icons_setting: &mut bool) -> bool {\r\n        let now_hidden = self.icons_hidden(*hide_icons_setting);\r\n        *hide_icons_setting = !now_hidden;\r\n        self.clean_desktop = false;\r\n        true\r\n    }\r\n\r\n    /// A double-click landed on empty desktop. Shift always means "icons only". Returns true when the saved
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
    fn icons_toggle_always_saves_the_setting() {
        let mut m = DesktopModel::default();
        let mut hide = false;
        assert!(m.toggle_icons_only(&mut hide) && hide);
        m.toggle_fences(false);
        assert!(m.toggle_icons_only(&mut hide) && !hide);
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
    fn toggling_fences_never_changes_the_real_icons() {
        for setting in [false, true] {
            let mut m = DesktopModel::default();
            let before = m.icons_hidden(setting);
            m.toggle_fences(false);
            assert_eq!(m.icons_hidden(setting), before, "hiding fences, setting={setting}");
            m.toggle_fences(false);
            assert_eq!(m.icons_hidden(setting), before, "showing fences, setting={setting}");
        }
    }
}
