// SPDX-License-Identifier: GPL-3.0-or-later

//! The service manager (ADR-0186): service files (`svc.rs`), the order
//! services start in and their restarts (`plan.rs`), and the session's
//! manager process (`manager.rs`, `warpine --services`).

pub(crate) use crate::wap::manifest;

pub mod manager;
pub mod plan;
pub mod svc;
