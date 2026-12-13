//! Inventory row 25, Progress bar.

use gorgon_petra::component::{
    progress, progress_indeterminate, progress_indeterminate_sm, progress_sm, progress_with_helper,
    section,
};
use gorgon_petra::input::InputEvent;
use gorgon_petra::tree::ViewNode;

use super::Page;
use super::common::{body, filled_body, sp};

/// The Progress bar page. Its only state is the host's clock, which the
/// indeterminate bars' block travels on.
#[derive(Default)]
pub struct ProgressBar {
    now: f64,
}

impl Page for ProgressBar {
    fn row(&self) -> &'static str {
        "Progress bar"
    }

    fn tick(&mut self, now: f64) {
        self.now = now;
    }

    fn body(&self) -> ViewNode {
        // Stretched, so every section card spans the page as the
        // catalog's own sections do; a plain column hugs each card to
        // its content and the cards stair-step.
        filled_body(
            "progress-sections",
            sp("spacing-07"),
            vec![
                section(
                    "bars",
                    "Determinate",
                    vec![body(
                        "progress",
                        sp("spacing.md"),
                        vec![
                            progress("prog-big", "Rebuild", 0.62),
                            progress_sm("prog-sm", "Upload", 0.25),
                            progress_with_helper("prog-help", "Index", 1.0, "Complete"),
                        ],
                    )],
                ),
                // VARIANTS row 366: no value, a block crossing the track.
                section(
                    "busy",
                    "Indeterminate",
                    vec![body(
                        "progress-busy",
                        sp("spacing.md"),
                        vec![
                            progress_indeterminate("prog-busy", "Scanning", self.now),
                            progress_indeterminate_sm("prog-busy-sm", "Scanning", self.now),
                        ],
                    )],
                ),
            ],
        )
    }

    fn handle(&mut self, _event: &InputEvent, _node: &str) -> bool {
        false
    }
}
