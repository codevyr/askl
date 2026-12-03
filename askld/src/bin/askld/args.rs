use clap::{ArgEnum, Args as ClapArgs, Parser, Subcommand};

/// Indexer for askl
#[derive(Parser, Debug)]
#[clap(author, version, about, long_about = None)]
pub struct Args {
    #[clap(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    Serve(ServeArgs),
    Auth(AuthArgs),
    Index(IndexArgs),
}

#[derive(ClapArgs, Debug)]
pub struct ServeArgs {
    /// Postgres connection string for the auth and index DB
    #[clap(long, env = "ASKL_DATABASE_URL")]
    pub database_url: String,

    /// Port to listen on
    #[clap(short, long, default_value = "80")]
    pub port: u16,

    /// Host to bind to
    #[clap(short = 'H', long, default_value = "127.0.0.1")]
    pub host: String,

    /// Enable tracing. Provide a file path to write the trace to.
    #[clap(short, long, action)]
    pub trace: Option<String>,

    /// Query timeout in seconds (PG statement_timeout + tokio timeout)
    #[clap(long, default_value = "5", env = "ASKL_QUERY_TIMEOUT")]
    pub query_timeout: u64,

    /// In-RAM SQL result cache budget in bytes (0 disables the cache)
    #[clap(long, default_value = "268435456", env = "ASKL_SQL_CACHE_BYTES")]
    pub sql_cache_bytes: usize,

    /// Max distinct symbols PER COMMAND (each selecting command gets its
    /// own budget; 0 = unlimited); per-request `?limit=` overrides the
    /// default, the `limits(symbols=N)` verb overrides per command
    #[clap(long, default_value = "100", env = "ASKL_MAX_RESULT_SYMBOLS")]
    pub max_result_symbols: usize,

    /// Cardinality-probe cap: statements whose probe returns at most this
    /// many instance ids are resolved exactly and read by id
    #[clap(long, default_value = "1000", env = "ASKL_PROBE_CAP")]
    pub probe_cap: usize,

    /// Per-node listing cap (assembly capping): the most rows any single
    /// per-node listing ships — instances per node and distinct out-edges
    /// per node (an edge's call sites are never capped: /query ships one
    /// edge per (from, to) pair and the edge endpoint pages the sites).
    /// Truncated listings are surfaced via `edges_truncated` /
    /// `instances_truncated` so a client can page the rest. 0 disables;
    /// per-request `?listing=` overrides; the `limits(listing=N)` verb
    /// overrides per command. Without a cap a single hub node's instance or
    /// edge listing can blow the 1 MB response ceiling (amdgpu: 931).
    #[clap(long, default_value = "100", env = "ASKL_LISTING_CAP")]
    pub listing_cap: usize,

    /// Boot-time planner-statistics refresh.
    ///
    /// `force` (the default) always runs ANALYZE — a couple of seconds, and
    /// the only setting that covers statistics which are the right size and
    /// the wrong distribution, the failure that motivated this.  `auto` only
    /// refreshes tables whose catalog entries look implausible; `off`
    /// disables the pass.  Never fatal in any mode.
    #[clap(long, arg_enum, default_value = "force", env = "ASKL_BOOT_ANALYZE")]
    pub boot_analyze: BootAnalyzeArg,

    /// Wall-clock budget for the boot-time refresh, in seconds (0 = no bound).
    /// On expiry the server logs and starts anyway: a maintenance pass must
    /// never turn into a health-check restart loop.
    ///
    /// ANALYZE samples a fixed 30k rows per table, so this is not a function
    /// of corpus size -- but on a cold cache those samples are 30k random
    /// reads per table, which is tens of seconds for a large deployment.  The
    /// budget is generous because expiring it means the boot pass silently
    /// stops happening on exactly the deployments that need it most.
    #[clap(long, default_value = "300", env = "ASKL_BOOT_ANALYZE_TIMEOUT")]
    pub boot_analyze_timeout: u64,

    /// Write every statement each `/query` and "load more" request issues
    /// to the log (standard error), one JSON line per statement with its
    /// SQL, bind types and bind VALUES (names, ids, paths: the request's
    /// data) after a line naming the request.  Off by default; read once at
    /// start-up.  For the kernel plan corpus (`perf/README.md`); the format
    /// is described in `sql_trace_log.rs`.
    #[clap(long, env = "ASKL_SQL_TRACE_LOG")]
    pub sql_trace_log: bool,

    /// Answer every core of two or more statements with the compiled core
    /// (`askld::statement::compiled`: nested tests from the plan's root).
    /// ON by default since unit A6; read once at start-up.  `off`
    /// (`--compile-core off` / `ASKL_COMPILE_CORE=off`) answers cores with
    /// the old executor, the worklist's notifications, instead.  The off
    /// value goes away with the worklist (unit A7, one release after A6).
    #[clap(
        long,
        env = "ASKL_COMPILE_CORE",
        default_value = "on",
        value_name = "on|off",
        parse(try_from_str = parse_on_off)
    )]
    pub compile_core: bool,
}

/// `on` / `off` (also `1` / `0`, `true` / `false`) for a switch that takes
/// a value.
fn parse_on_off(value: &str) -> Result<bool, String> {
    match value {
        "on" | "1" | "true" => Ok(true),
        "off" | "0" | "false" => Ok(false),
        other => Err(format!("expected `on` or `off`, not `{other}`")),
    }
}

/// CLI mirror of [`index::db_diesel::BootAnalyze`].  Kept here so the `index`
/// crate does not grow a clap dependency for one enum.
#[derive(ArgEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootAnalyzeArg {
    Off,
    Auto,
    Force,
}

impl From<BootAnalyzeArg> for index::db_diesel::BootAnalyze {
    fn from(arg: BootAnalyzeArg) -> Self {
        match arg {
            BootAnalyzeArg::Off => index::db_diesel::BootAnalyze::Off,
            BootAnalyzeArg::Auto => index::db_diesel::BootAnalyze::Auto,
            BootAnalyzeArg::Force => index::db_diesel::BootAnalyze::Force,
        }
    }
}

#[derive(ClapArgs, Debug)]
pub struct AuthArgs {
    /// Port to call on localhost
    #[clap(short, long, default_value = "80")]
    pub port: u16,

    #[clap(subcommand)]
    pub command: AuthCommand,
}

#[derive(Subcommand, Debug)]
pub enum AuthCommand {
    CreateApiKey {
        #[clap(long)]
        email: String,
        #[clap(long)]
        name: Option<String>,
        #[clap(long, action)]
        json: bool,
        /// RFC3339 timestamp, e.g. 2026-01-01T00:00:00Z
        #[clap(long)]
        expires_at: Option<String>,
    },
    RevokeApiKey {
        #[clap(long)]
        token_id: String,
        #[clap(long, action)]
        json: bool,
    },
    ListApiKeys {
        #[clap(long)]
        email: String,
        #[clap(long, action)]
        json: bool,
    },
}

#[derive(ClapArgs, Debug)]
pub struct IndexArgs {
    #[clap(subcommand)]
    pub command: IndexCommand,
}

#[derive(Subcommand, Debug)]
pub enum IndexCommand {
    Upload {
        /// Path to index: a file (single Project .pb) or directory (multi-file output)
        index: String,
        /// askld base URL
        #[clap(long, default_value = "http://127.0.0.1:80")]
        url: String,
        /// Bearer token (falls back to ASKL_TOKEN)
        #[clap(long)]
        token: Option<String>,
        /// Override project name from the protobuf payload
        #[clap(long)]
        project: Option<String>,
        /// Request timeout in seconds (0 disables timeout)
        #[clap(long, default_value = "180")]
        timeout: u64,
        /// Print JSON response only
        #[clap(long, action)]
        json: bool,
        /// Max concurrent in-flight chunk uploads (1 = sequential)
        #[clap(long, default_value = "1")]
        window: usize,
        /// Delete any existing project with the same name and start fresh
        #[clap(long, action)]
        force: bool,
    },
    ListProjects {
        /// askld base URL
        #[clap(long, default_value = "http://127.0.0.1:80")]
        url: String,
        /// Bearer token (falls back to ASKL_TOKEN)
        #[clap(long)]
        token: Option<String>,
        /// Request timeout in seconds (0 disables timeout)
        #[clap(long, default_value = "180")]
        timeout: u64,
        /// Print JSON response only
        #[clap(long, action)]
        json: bool,
    },
    GetProject {
        /// Project id to fetch
        #[clap(long)]
        id: Option<i32>,
        /// Project name to fetch
        #[clap(long)]
        name: Option<String>,
        /// askld base URL
        #[clap(long, default_value = "http://127.0.0.1:80")]
        url: String,
        /// Bearer token (falls back to ASKL_TOKEN)
        #[clap(long)]
        token: Option<String>,
        /// Request timeout in seconds (0 disables timeout)
        #[clap(long, default_value = "180")]
        timeout: u64,
        /// Print JSON response only
        #[clap(long, action)]
        json: bool,
    },
    DeleteProject {
        /// Project id to delete
        #[clap(long)]
        id: Option<i32>,
        /// Project name to delete
        #[clap(long)]
        name: Option<String>,
        /// askld base URL
        #[clap(long, default_value = "http://127.0.0.1:80")]
        url: String,
        /// Bearer token (falls back to ASKL_TOKEN)
        #[clap(long)]
        token: Option<String>,
        /// Request timeout in seconds (0 disables timeout)
        #[clap(long, default_value = "180")]
        timeout: u64,
        /// Print JSON response only
        #[clap(long, action)]
        json: bool,
    },
}

impl IndexCommand {
    pub fn error_context(&self) -> &'static str {
        match self {
            IndexCommand::Upload { .. } => "Failed to upload index",
            IndexCommand::ListProjects { .. } => "Failed to list projects",
            IndexCommand::GetProject { .. } => "Failed to get project",
            IndexCommand::DeleteProject { .. } => "Failed to delete project",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn try_serve(argv: &[&str]) -> Result<Args, clap::Error> {
        let mut full = vec!["askld", "serve", "--database-url", "postgres://unused"];
        full.extend_from_slice(argv);
        Args::try_parse_from(full)
    }

    fn serve(argv: &[&str]) -> ServeArgs {
        match try_serve(argv).unwrap().command {
            Command::Serve(serve) => serve,
            other => panic!("not serve: {other:?}"),
        }
    }

    /// The compiled core is on unless turned off (unit A6), by
    /// `--compile-core off` or `ASKL_COMPILE_CORE=off`.  This is the only
    /// test that sets the variable.
    #[test]
    fn the_compiled_core_is_on_unless_turned_off() {
        const VAR: &str = "ASKL_COMPILE_CORE";
        std::env::remove_var(VAR);
        assert!(serve(&[]).compile_core);
        assert!(!serve(&["--compile-core", "off"]).compile_core);
        assert!(serve(&["--compile-core", "on"]).compile_core);
        assert!(try_serve(&["--compile-core", "maybe"]).is_err());
        for (value, on) in [
            ("on", true),
            ("1", true),
            ("true", true),
            ("off", false),
            ("0", false),
            ("false", false),
        ] {
            std::env::set_var(VAR, value);
            let parsed = serve(&[]).compile_core;
            std::env::remove_var(VAR);
            assert_eq!(parsed, on, "{VAR}={value}");
        }
    }

    /// The SQL trace log is decided when the arguments are parsed, once, at
    /// start-up: by `--sql-trace-log` or `ASKL_SQL_TRACE_LOG`.  Off unless
    /// asked for; `0` and `false` say off.  This is the only test that sets
    /// the variable.
    #[test]
    fn the_sql_trace_log_is_off_unless_asked_for() {
        const VAR: &str = "ASKL_SQL_TRACE_LOG";
        std::env::remove_var(VAR);
        assert!(!serve(&[]).sql_trace_log);
        assert!(serve(&["--sql-trace-log"]).sql_trace_log);
        for (value, on) in [("1", true), ("true", true), ("0", false), ("false", false)] {
            std::env::set_var(VAR, value);
            let parsed = serve(&[]).sql_trace_log;
            std::env::remove_var(VAR);
            assert_eq!(parsed, on, "{VAR}={value}");
        }
    }
}
