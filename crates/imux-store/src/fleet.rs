//! The fleet's inventory (`imux fleet`), kept here once it is changed
//! from imux (`imux fleet add`, `tag`, `untag`, `remove`): from then the
//! store's is every session's, `fleet.toml` read only until then, and
//! again after `imux fleet reset`. Changing it is an admin's: a node's
//! options are words of the program reaching it (`ssh -o ...`).

use serde_json::{Value, json};

use crate::database::{Database, said};

/// The methods, and the role each needs.
pub(crate) const METHODS: [(&str, imux_kernel::Role); 3] = {
    use imux_kernel::Role::{Admin, Operator};
    [
        ("store.fleet", Operator),
        ("store.fleet.edit", Admin),
        ("store.fleet.reset", Admin),
    ]
};

/// What is told when the inventory changed: the fleet reads it again.
pub(crate) const CHANGED_TOPIC: &str = "store.fleet.changed";

/// Answers `method`, if it is one of these: `store.fleet` gives `{text,
/// at}` (`text` null while none is kept), `store.fleet.edit` makes an
/// edit ([`imux_fleet::edit`]) to the kept inventory, else to
/// `fleet.toml` (its first), `store.fleet.reset` forgets it.
pub(crate) fn call(db: &Database, method: &str, params: &Value) -> Option<Result<Value, String>> {
    Some(match method {
        "store.fleet" => db.fleet().map(|kept| match kept {
            Some((text, at)) => json!({ "text": text, "at": said(at) }),
            None => json!({ "text": null, "at": null }),
        }),
        "store.fleet.edit" => edit(db, params),
        "store.fleet.reset" => db.forget_fleet().map(|()| {
            copy(None);
            json!({})
        }),
        _ => return None,
    })
}

/// The inventory kept (none: `None`) copied where a session whose store
/// does not answer reads it ([`imux_fleet::store_copy`]): as the store
/// opens, and with every change.
pub(crate) fn sync_copy(db: &Database) {
    match db.fleet() {
        Ok(kept) => copy(kept.as_ref().map(|(text, _)| text.as_str())),
        Err(err) => imux_kernel::complain!("imux store: the fleet's inventory: {err}"),
    }
}

fn copy(text: Option<&str>) {
    if let Err(err) = imux_fleet::keep_store_copy(text) {
        imux_kernel::complain!("imux store: the fleet's inventory's copy: {err}");
    }
}

/// `store.fleet.edit`: the kept inventory, else the file's, edited.
fn edit(db: &Database, params: &Value) -> Result<Value, String> {
    let text = match db.fleet()? {
        Some((text, _)) => text,
        None => match imux_fleet::default_path() {
            Some(path) => match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(err) => return Err(format!("{}: {err}", path.display())),
            },
            None => String::new(),
        },
    };
    let edited = imux_fleet::edit(&text, params)?;
    db.keep_fleet(&edited)?;
    copy(Some(&edited));
    let nodes = imux_fleet::Fleet::read(&edited).map_or(0, |fleet| fleet.nodes.len());
    Ok(json!({ "nodes": nodes }))
}

/// Whether `method` changes the inventory.
pub(crate) fn changes(method: &str) -> bool {
    matches!(method, "store.fleet.edit" | "store.fleet.reset")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_admin_changes_the_inventory() {
        for (method, role) in METHODS {
            let wanted = if changes(method) {
                imux_kernel::Role::Admin
            } else {
                imux_kernel::Role::Operator
            };
            assert_eq!(role, wanted, "{method}");
        }
    }
}
