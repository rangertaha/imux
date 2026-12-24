//! The store's tables, as `SeaORM` entities: one module a table, its rows
//! a `Model`. What was a graph's edge (a run's `needs` and `pipe`, the
//! architecture's calls) is a table of its own, keyed by both ends.
//!
//! Times a person reads are `at` (UTC, said as RFC 3339); the spans keep
//! the microseconds i3tui times them by (`at_us`), the input history the
//! milliseconds its entries carry (`at_ms`).

#![allow(
    clippy::wildcard_imports,
    clippy::option_option,
    clippy::struct_field_names,
    reason = "each table's module takes SeaORM's prelude whole, as its derives expect"
)]

use sea_orm::entity::prelude::*;

/// Every event of the topics kept: the session's history and audit log.
pub(crate) mod event {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "event")]
    pub(crate) struct Model {
        #[sea_orm(primary_key)]
        pub(crate) id: i64,
        pub(crate) session: String,
        pub(crate) topic: String,
        pub(crate) data: Json,
        #[sea_orm(indexed)]
        pub(crate) at: DateTimeUtc,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// What panes wrote, a chunk a row, by its place (`seq`), never by the
/// clock: rows of one batch share a time.
pub(crate) mod archive {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "archive")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) seq: i64,
        pub(crate) session: String,
        pub(crate) pane: i64,
        pub(crate) title: String,
        pub(crate) text: String,
        /// `text` lowercased as Rust does it (every script, not only
        /// ASCII as SQLite's `lower` does): what a search tests.
        pub(crate) lower: String,
        pub(crate) at: DateTimeUtc,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// A plan's run (`imux dag`).
pub(crate) mod dag_run {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "dag_run")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) run: String,
        pub(crate) plan: Option<Json>,
        pub(crate) state: Option<Json>,
        pub(crate) began: Option<DateTimeUtc>,
        pub(crate) ended: Option<DateTimeUtc>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// A task of a run, by run and name.
pub(crate) mod dag_task {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "dag_task")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) run: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) task: String,
        pub(crate) command: Option<Json>,
        pub(crate) node: Option<Json>,
        pub(crate) state: Option<Json>,
        pub(crate) pane: Option<Json>,
        pub(crate) code: Option<Json>,
        pub(crate) at: Option<DateTimeUtc>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// Task `task` of `run` needs task `need` done first.
pub(crate) mod dag_need {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "dag_need")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) run: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) task: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) need: String,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// Task `from` of `run` pipes into task `to`, by those ends.
pub(crate) mod dag_pipe {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "dag_pipe")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) run: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) from_task: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) to_task: String,
        pub(crate) from_end: Option<Json>,
        pub(crate) to_end: Option<Json>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// A note, kept for good (the person's to take away).
pub(crate) mod note {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "note")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) id: String,
        pub(crate) title: Option<Json>,
        pub(crate) text: String,
        /// `title` and `text`, lowercased: what a search tests.
        pub(crate) lower: String,
        pub(crate) at: DateTimeUtc,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// A context channel (FDC3's), as the session last changed them: kept
/// for good, every session's (the config's only seed them while none is
/// kept). Its place in the list is its key.
pub(crate) mod fdc3_channel {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "fdc3_channel")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) place: i32,
        pub(crate) id: String,
        pub(crate) name: String,
        /// `#rrggbb`.
        pub(crate) colour: String,
        pub(crate) description: String,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// An input history entry, by session, time and number: a command's end
/// fills in its row.
pub(crate) mod typed {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "typed")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) session: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) at_ms: i64,
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) entry: i64,
        pub(crate) kind: Option<String>,
        pub(crate) text: String,
        pub(crate) lower: String,
        pub(crate) pane: Option<Json>,
        pub(crate) status: Option<Json>,
        pub(crate) took_ms: Option<Json>,
        #[sea_orm(indexed)]
        pub(crate) at: DateTimeUtc,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// A chat message, by its id (one heard over the mesh under its peer).
pub(crate) mod chat {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "chat")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) id: String,
        pub(crate) from: Option<Json>,
        pub(crate) name: Option<Json>,
        pub(crate) text: String,
        pub(crate) lower: String,
        pub(crate) me: bool,
        pub(crate) to: Option<Json>,
        pub(crate) agent: bool,
        #[sea_orm(indexed)]
        pub(crate) at: DateTimeUtc,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// A metrics sample of a session (`metrics.sample`), as it came.
pub(crate) mod metric {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "metric")]
    pub(crate) struct Model {
        #[sea_orm(primary_key)]
        pub(crate) id: i64,
        pub(crate) session: String,
        pub(crate) sample: Json,
        #[sea_orm(indexed)]
        pub(crate) at: DateTimeUtc,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// An instrumentation span (`perf.spans`): its fields as they came, and
/// the session that sent it.
pub(crate) mod span {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "span")]
    pub(crate) struct Model {
        #[sea_orm(primary_key)]
        pub(crate) id: i64,
        pub(crate) session: String,
        pub(crate) sid: Option<Json>,
        pub(crate) parent: Option<Json>,
        pub(crate) node: String,
        pub(crate) parent_node: Option<String>,
        pub(crate) path: Option<Json>,
        pub(crate) detail: Option<Json>,
        #[sea_orm(indexed)]
        pub(crate) at_us: i64,
        pub(crate) took_us: i64,
        pub(crate) thread: Option<Json>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// A node of the architecture's graph, as spans name it.
pub(crate) mod perf_node {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "perf_node")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) name: String,
        pub(crate) seen: DateTimeUtc,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// Node `from` called node `to`: how often, for how long in all.
pub(crate) mod perf_call {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "perf_call")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) from: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) to: String,
        pub(crate) count: i64,
        pub(crate) took_us: i64,
        pub(crate) seen: DateTimeUtc,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// What `mesh.toml` says, as JSON: one row, `machine`.
/// The fleet's inventory as last changed from imux: one row, `machine`,
/// the inventory written as `fleet.toml` is.
pub(crate) mod fleet_inventory {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "fleet_inventory")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) id: String,
        pub(crate) text: String,
        pub(crate) at: DateTimeUtc,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// Where a chunk of a file sent or taken by `imux cp` is (`chunks.rs`):
/// by its hash and the file, where in it, and the file as it was then
/// (its size, modified time and inode), so a file changed since is never
/// taken for it.
pub(crate) mod file_chunk {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "file_chunk")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) hash: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) path: String,
        pub(crate) offset: i64,
        pub(crate) len: i64,
        pub(crate) size: i64,
        pub(crate) mtime_ns: i64,
        pub(crate) inode: i64,
        #[sea_orm(indexed)]
        pub(crate) at_ms: i64,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) mod mesh_config {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "mesh_config")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) id: String,
        pub(crate) config: Json,
        pub(crate) at: DateTimeUtc,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// Peers revoked here and revocation lists taken: one row, `machine`,
/// only ever added to.
pub(crate) mod mesh_trust {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "mesh_trust")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) id: String,
        pub(crate) revoked: Json,
        pub(crate) revocations: Json,
        /// Added after: NULL in a row kept before it.
        pub(crate) handovers: Option<Json>,
        pub(crate) at: DateTimeUtc,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// A node's last word on one of its peers, by session and peer ID.
pub(crate) mod mesh_peer {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "mesh_peer")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) session: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) peer: String,
        pub(crate) name: Option<Json>,
        pub(crate) connected: Option<Json>,
        pub(crate) addr: Option<Json>,
        pub(crate) until: Option<Json>,
        pub(crate) at_ms: Option<Json>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// A mesh key, sealed: by its name (`node`, this machine's identity), its
/// kind and public half in the clear, its private half sealed by the mesh
/// (the store never sees it open).
pub(crate) mod mesh_key {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "mesh_key")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) name: String,
        pub(crate) kind: String,
        pub(crate) public: String,
        pub(crate) sealed: String,
        pub(crate) at: DateTimeUtc,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// Where a session's node takes the machine's shell commands.
pub(crate) mod mesh_door {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "mesh_door")]
    pub(crate) struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub(crate) session: String,
        pub(crate) path: String,
        pub(crate) peer: String,
        pub(crate) at: DateTimeUtc,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub(crate) enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}
