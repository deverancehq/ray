//! The libraries that come with Rose, written in Rose. Their native parts are
//! in the runtime.

/// Libraries written in Rose that come with the compiler, by import name. The
/// first one holds the list methods.
pub const LIBRARIES: &[(&str, &str)] = &[
    ("list", include_str!("../rose/list.rose")),
    ("bytes", include_str!("../rose/bytes.rose")),
    ("text", include_str!("../rose/text.rose")),
    ("math", include_str!("../rose/math.rose")),
    ("bits", include_str!("../rose/bits.rose")),
    ("time", include_str!("../rose/time.rose")),
    ("files", include_str!("../rose/files.rose")),
    ("paths", include_str!("../rose/paths.rose")),
    ("process", include_str!("../rose/process.rose")),
    ("environment", include_str!("../rose/environment.rose")),
    ("random", include_str!("../rose/random.rose")),
    ("log", include_str!("../rose/log.rose")),
    ("json", include_str!("../rose/json.rose")),
    ("http", include_str!("../rose/http.rose")),
    ("net", include_str!("../rose/net.rose")),
    ("channels", include_str!("../rose/channels.rose")),
    ("websockets", include_str!("../rose/websockets.rose")),
    ("sqlite", include_str!("../rose/sqlite.rose")),
    ("postgres", include_str!("../rose/postgres.rose")),
    ("crypto", include_str!("../rose/crypto.rose")),
];
