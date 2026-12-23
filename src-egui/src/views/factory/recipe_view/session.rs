//! What the open recipe drawer remembers between frames: whether it came
//! back with unsaved edits, and how its Save went.

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Save {
    #[default]
    Idle,
    Saving,
    Saved,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Session {
    frame: u64,
    pub restored: bool,
    pub save: Save,
}

impl Session {
    /// This frame's session. A gap in the frames means the drawer was closed,
    /// so it starts over; `kept_edits` is whether unsaved edits were waiting.
    pub fn at(last: Option<Self>, frame: u64, kept_edits: bool) -> Self {
        match last.filter(|s| frame <= s.frame + 1) {
            Some(s) => Self { frame, ..s },
            None => Self {
                frame,
                restored: kept_edits,
                save: Save::Idle,
            },
        }
    }

    pub fn settle(&mut self, dirty: bool, refused: bool) {
        self.save = match self.save {
            Save::Saving if refused => Save::Idle,
            Save::Saving if !dirty => Save::Saved,
            Save::Saved if dirty => Save::Idle,
            other => other,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restored_is_decided_when_the_drawer_opens() {
        let open = Session::at(None, 5, true);
        assert!(open.restored);
        assert!(Session::at(Some(open), 6, false).restored);
        assert!(!Session::at(Some(open), 9, false).restored);
        assert!(!Session::at(None, 9, false).restored);
    }

    #[test]
    fn a_save_is_pending_until_the_draft_is_clean_or_refused() {
        let mut s = Session {
            save: Save::Saving,
            ..Default::default()
        };
        s.settle(true, false);
        assert_eq!(s.save, Save::Saving);
        s.settle(false, false);
        assert_eq!(s.save, Save::Saved);
        s.settle(true, false);
        assert_eq!(s.save, Save::Idle);
        s.save = Save::Saving;
        s.settle(true, true);
        assert_eq!(s.save, Save::Idle);
    }
}
