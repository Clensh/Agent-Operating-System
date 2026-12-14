//! A guarded edit creates a temporary file, exchanges it with a known
//! destination and deletes the displaced file. Only a complete same-directory
//! sequence can preserve the inventory. All events share one read budget.
use super::super::{Index, files};
use rustix::fs::inotify::{Event, ReadFlags as F};

fn rules(name: &str) -> bool {
    [
        ".git",
        ".gitignore",
        ".gitmodules",
        ".gitattributes",
        "exclude",
    ]
    .iter()
    .any(|rule| name.eq_ignore_ascii_case(rule))
}

fn temporary(name: &str) -> bool {
    name.strip_prefix(files::EDIT_PREFIX)
        .is_some_and(|id| id.len() == 36 && uuid::Uuid::try_parse(id).is_ok())
}

#[derive(Default, Clone, Copy)]
enum Next {
    #[default]
    Create,
    FromTemp,
    ToDestination(u32),
    FromDestination(u32),
    ToTemp(u32),
    Remove,
}

#[derive(Default)]
pub(super) struct Exchanges {
    next: Next,
    directory: i32,
    temp: String,
    path: String,
}

impl Exchanges {
    pub fn complete(&self) -> bool {
        matches!(self.next, Next::Create)
    }

    pub fn accept(&mut self, event: &Event<'_>, parent: &str, name: &str, index: &Index) -> bool {
        use Next::*;
        // A prior writer may close during any move. Content is reopened on
        // every read. Ignore rules and metadata can change the inventory.
        if matches!(event.events(), F::MODIFY | F::CLOSE_WRITE) {
            return !rules(name);
        }
        if !self.complete() && self.directory != event.wd() {
            return false;
        }
        let cookie = event.cookie();
        self.next = match (self.next, event.events()) {
            (Create, F::CREATE) if temporary(name) => {
                self.directory = event.wd();
                self.temp.clear();
                self.temp.push_str(name);
                FromTemp
            }
            (FromTemp, F::MOVED_FROM) if self.temp == name && cookie != 0 => ToDestination(cookie),
            (ToDestination(first), F::MOVED_TO) if first == cookie && !rules(name) => {
                self.path.clear();
                if !parent.is_empty() {
                    self.path.push_str(parent);
                    self.path.push('/');
                }
                self.path.push_str(name);
                FromDestination(first)
            }
            (FromDestination(first), F::MOVED_FROM)
                if cookie != 0 && first != cookie && self.path.rsplit('/').next() == Some(name) =>
            {
                ToTemp(cookie)
            }
            (ToTemp(second), F::MOVED_TO) if second == cookie && self.temp == name => Remove,
            (Remove, F::DELETE) if self.temp == name => {
                // Two ordinary renames can leave the destination missing.
                // Reopen the exact path under the pinned checkout.
                if !index.contains(&self.path)
                    || !files::open_relative(&index.root, &self.path, false)
                        .is_ok_and(|f| f.metadata().is_ok_and(|meta| meta.is_file()))
                {
                    return false;
                }
                Create
            }
            _ => return false,
        };
        true
    }
}
