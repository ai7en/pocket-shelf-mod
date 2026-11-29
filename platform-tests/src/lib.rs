//! The Vita platform modules with no system calls, included by path from
//! `vita/src/platform/` so their tests run on the desktop. RetroArch
//! playlists in `.samples/retroarch-playlists` (not in git) are read too when
//! `RETROARCH_SAMPLES` names the folder (`make test` sets it).

#[path = "../../vita/src/platform/accent.rs"]
pub mod accent;
#[path = "../../vita/src/platform/adrenaline_config.rs"]
pub mod adrenaline_config;
#[path = "../../vita/src/platform/cso.rs"]
pub mod cso;
#[path = "../../vita/src/platform/dds.rs"]
pub mod dds;
#[path = "../../vita/src/platform/emu4vita.rs"]
pub mod emu4vita;
#[path = "../../vita/src/platform/headbin.rs"]
pub mod headbin;
#[path = "../../vita/src/platform/iso.rs"]
pub mod iso;
#[path = "../../vita/src/platform/retroarch.rs"]
pub mod retroarch;
#[path = "../../vita/src/platform/seplugins.rs"]
pub mod seplugins;
#[path = "../../vita/src/platform/shrink.rs"]
pub mod shrink;
#[path = "../../vita/src/platform/webproto.rs"]
pub mod webproto;
#[path = "../../vita/src/platform/taiconfig.rs"]
pub mod taiconfig;
