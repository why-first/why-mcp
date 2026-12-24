//! Why MCP: serves the Why of one or more repositories as a graph with full-text search.

pub mod config;
pub mod discovery;
pub mod fresh;
pub mod glob;
pub mod graph;
pub mod ingest;
pub mod json;
pub mod mcp;
mod startup;
pub mod telemetry;
pub mod tools;
pub mod web;
pub mod yaml;
