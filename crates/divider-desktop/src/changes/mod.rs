//! Agent changes in the desktop (spec 017), the platform-independent part: the Changes mode's
//! model (list, timeline, expansion, `seq` dropping, `changes.changed` routing) and the diff
//! card's rules (view choice, hunk markers, line mapping, revert wording). The GPUI views are
//! in `ui::changes`.

pub mod diff_card;
pub mod model;
