//! The Discord bot of a LibreTRV server, a program of its own.
//!
//! It has no way into trvd but the HTTP API that everyone uses ([`trove`]): the public addresses for its commands,
//! the device sign-in to link a player, and the feed of events that `api.feed` in trvd.yaml gives its app. Discord
//! speaks to it over the gateway ([`gateway`]), a connection that the bot opens itself, so nothing listens for
//! strangers and no port is opened.

pub mod alerts;
pub mod arrivals;
mod card;
pub mod commands;
pub mod config;
pub mod discord;
pub mod gateway;
pub mod guard;
mod http;
mod invites;
pub mod links;
pub mod members;
pub mod moderation;
mod picture;
pub mod posts;
pub mod publish;
pub mod reporters;
pub mod state;
pub mod text;
pub mod tickets;
pub mod trove;

use std::sync::{Mutex, MutexGuard, PoisonError};

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
