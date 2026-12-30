//! The sea of a family that fills its own, the adventure2 worlds' (the Everdark's, the Drowned
//! World's, the Igneous Islands' of lava). Its liquid stands to the family's sea level over every natural column under it.
//! In the Everdark, the land's ponds hold the sea's water at its level.

use super::super::LiquidKind;

/// A family's own sea: its top and its liquid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sea {
    pub(crate) level: i32,
    pub(crate) kind: LiquidKind,
}

impl Sea {
    /// The liquid over ground whose top is `height`: the sea's, to its level, where the ground
    /// lies under it.
    pub(crate) fn over(self, height: i32) -> Option<(i32, LiquidKind)> {
        (height < self.level).then_some((self.level, self.kind))
    }
}
