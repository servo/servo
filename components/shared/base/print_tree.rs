/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::fmt::{Display, Write};

/// A struct that makes it easier to print out a pretty tree of data, which
/// can be visually scanned more easily.
pub struct PrintTree {
    /// The current level of recursion.
    level: u32,

    /// An item which is queued up, so that we can determine if we need
    /// a mid-tree prefix or a branch ending prefix.
    queued_item: Option<String>,

    /// For logging on platforms where stdout is unavailable.
    log_output: String,
}

macro_rules! tree_print {
    ($self:expr, $($arg:tt)*) => {{
        print!($($arg)*);
        if log::log_enabled!(log::Level::Info) {
            write!($self.log_output, $($arg)*).unwrap();
        }
    }};
}

macro_rules! tree_println {
    ($self:expr, $($arg:tt)*) => {{
        println!($($arg)*);
        if log::log_enabled!(log::Level::Info) {
            write!($self.log_output, $($arg)*).unwrap();
            log::info!("{}", $self.log_output);
            $self.log_output.clear();
        }
    }};
}

impl PrintTree {
    pub fn new(title: impl Display) -> PrintTree {
        let mut print_tree = PrintTree {
            level: 1,
            queued_item: None,
            log_output: String::new(),
        };

        tree_println!(print_tree, "\u{250c} {title}");

        print_tree
    }

    /// Descend one level in the tree with the given title string.
    pub fn new_level(&mut self, queued_title: String) {
        self.flush_queued_item("\u{251C}\u{2500}");

        self.print_level_prefix();

        let items: Vec<&str> = queued_title.split('\n').collect();
        tree_println!(self, "\u{251C}\u{2500} {}", items[0]);
        for item in items.iter().skip(1) {
            self.print_level_child_indentation();
            tree_println!(self, "{item}");
        }

        self.level += 1;
    }

    /// Ascend one level in the tree.
    pub fn end_level(&mut self) {
        self.flush_queued_item("\u{2514}\u{2500}");
        self.level -= 1;
    }

    /// Add an item to the current level in the tree.
    pub fn add_item(&mut self, text: String) {
        self.flush_queued_item("\u{251C}\u{2500}");
        self.queued_item = Some(text);
    }

    fn print_level_prefix(&mut self) {
        for _ in 0..self.level {
            tree_print!(self, "\u{2502}  ");
        }
    }

    fn print_level_child_indentation(&mut self) {
        for _ in 0..(self.level + 1) {
            tree_print!(self, "\u{2502}  ");
        }
        tree_print!(self, "{}", "       ");
    }

    fn flush_queued_item(&mut self, prefix: &str) {
        if let Some(queued_item) = self.queued_item.take() {
            self.print_level_prefix();
            let items: Vec<&str> = queued_item.split('\n').collect();
            tree_println!(self, "{} {}", prefix, items[0]);
            for item in items.iter().skip(1) {
                self.print_level_child_indentation();
                tree_println!(self, "{item}");
            }
        }
    }
}

impl Drop for PrintTree {
    fn drop(&mut self) {
        self.flush_queued_item("\u{2514}\u{2500}");
    }
}
