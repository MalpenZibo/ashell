//! D-Bus proxy for `net.connman.iwd.KnownNetwork`, a network iwd has saved.
use zbus::proxy;

#[proxy(interface = "net.connman.iwd.KnownNetwork", assume_defaults = true)]
pub trait KnownNetwork {
    fn forget(&self) -> zbus::Result<()>;
}
