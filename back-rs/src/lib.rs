//! Refleja API — reescritura en Rust del backend FastAPI (`back/`).
//! Cada módulo cita el código Python que replica. Ya no está en el árbol: `git show python-backend-final:back/app/main.py`.
pub mod app;
pub mod client;
pub mod config;
pub mod db;
pub mod error;
pub mod form_meta;
pub mod http;
pub mod municipios;
pub mod rate_limit;
pub mod repo;
pub mod routes;
pub mod security;
pub mod timefmt;
pub mod turnstile;
pub mod validate;
