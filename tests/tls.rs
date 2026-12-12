//! Connections to the sources and from the devices prefer the post-quantum key
//! exchange and keep the classic ones for servers that do not know it.

use rustls::NamedGroup;

#[test]
fn post_quantum_key_exchange_comes_first() {
    let groups: Vec<NamedGroup> = rustls::crypto::aws_lc_rs::default_provider()
        .kx_groups
        .iter()
        .map(|group| group.name())
        .collect();
    assert_eq!(
        groups.first(),
        Some(&NamedGroup::X25519MLKEM768),
        "{groups:?}"
    );
    assert!(groups.contains(&NamedGroup::X25519), "{groups:?}");
    assert!(groups.contains(&NamedGroup::secp256r1), "{groups:?}");
}
