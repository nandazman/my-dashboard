//! Port of the dashboard's skills.js, sync.js and the two skills endpoints of server.js.

mod inventory;
mod lines;
mod program;
mod server;
mod sync;

pub use inventory::{
    Evidence, Frontmatter, Skill, Usage, areas_of, frontmatter, inventory, source_of, usage,
    written_by,
};
pub use lines::each_line;
pub use program::{program, program_on};
pub use server::{HostChecked, router, router_for};
pub use sync::{SkillSync, SyncReport};
