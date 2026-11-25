//! Lease policy over the raw `factory_leases` rows: acquiring the task,
//! workspace, session and hot-file leases a run needs, all or none, and
//! releasing them when the run settles.
