//! The libraries that come with Ray, written in Ray. Their native parts are
//! in the runtime.

/// Libraries written in Ray that come with the compiler, by import name. The
/// first one holds the list methods.
pub const LIBRARIES: &[(&str, &str)] = &[
    ("list", include_str!("../ray/list.ray")),
    ("reflect", include_str!("../ray/reflect.ray")),
    ("bytes", include_str!("../ray/bytes.ray")),
    ("text", include_str!("../ray/text.ray")),
    ("console", include_str!("../ray/console.ray")),
    ("math", include_str!("../ray/math.ray")),
    ("bits", include_str!("../ray/bits.ray")),
    ("time", include_str!("../ray/time.ray")),
    ("files", include_str!("../ray/files.ray")),
    ("paths", include_str!("../ray/paths.ray")),
    ("process", include_str!("../ray/process.ray")),
    ("terminal", include_str!("../ray/terminal.ray")),
    ("environment", include_str!("../ray/environment.ray")),
    ("random", include_str!("../ray/random.ray")),
    ("log", include_str!("../ray/log.ray")),
    ("json", include_str!("../ray/json.ray")),
    ("http", include_str!("../ray/http.ray")),
    ("network", include_str!("../ray/network.ray")),
    ("memory", include_str!("../ray/memory.ray")),
    ("channels", include_str!("../ray/channels.ray")),
    ("state", include_str!("../ray/state.ray")),
    ("websockets", include_str!("../ray/websockets.ray")),
    ("sqlite", include_str!("../ray/sqlite.ray")),
    ("postgres", include_str!("../ray/postgres.ray")),
    ("crypto", include_str!("../ray/crypto.ray")),
    ("compression", include_str!("../ray/compression.ray")),
    ("ffi", include_str!("../ray/ffi.ray")),
];
