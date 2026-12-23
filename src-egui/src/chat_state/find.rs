//! Find is per workspace and lives only for the lifetime of this UI.
//! Reopening the bar keeps the same query and selected occurrence.
#[derive(Default, Debug)]
pub struct Find {
    pub open: bool,
    pub query: String,
    pub index: usize,
    pub total: usize,
    pub pending: bool,
    pub focus: bool,
    /// Center this hit once. Later wheel or trackpad input remains free.
    pub seek: bool,
}

impl Find {
    pub fn open(&mut self) {
        self.open = true;
        self.focus = true;
        self.seek = true;
    }
    pub fn changed(&mut self) {
        self.index = 0;
        self.total = 0;
        self.pending = !self.query.is_empty();
        self.seek = true;
    }
    pub fn step(&mut self, forward: bool) {
        if self.pending || self.total == 0 {
            return;
        }
        self.index = if forward {
            (self.index + 1) % self.total
        } else {
            (self.index + self.total - 1) % self.total
        };
        self.seek = true;
    }
    pub fn update_total(&mut self, total: usize, pending: bool) {
        self.pending = pending;
        if !pending && self.index >= total {
            self.index = 0;
        }
        self.total = total;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn find_wraps_preserves_selection_on_reopen_and_clamps_after_edits() {
        let mut find = Find::default();
        find.open();
        find.step(false);
        find.query = "term".into();
        find.changed();
        find.update_total(5, false);
        find.step(false);
        assert_eq!(find.index, 4);
        find.open = false;
        find.open();
        assert_eq!((find.index, find.query.as_str()), (4, "term"));
        find.step(true);
        assert_eq!(find.index, 0);
        find.step(false);
        find.update_total(1, true);
        assert_eq!(find.index, 4);
        find.update_total(1, false);
        assert_eq!(find.index, 0);
    }
}
