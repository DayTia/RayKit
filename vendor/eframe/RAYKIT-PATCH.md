# eframe 0.31.1

This is the local source of the upstream eframe 0.31.1 package, used under Apache-2.0 (see LICENSE-APACHE). The upstream package checksum is d0dfe0859f3fb1bc6424c57d41e10e9093fe938f426b691e42272c2f336d915c. The package was copied from the project's existing offline Cargo cache.

RayKit changes in this copy:

- The native WGPU integration waits for viewport setup and teardown futures with a small condition-variable waker. This replaces the optional pollster dependency for this path and permits building with the existing Windows cache.
- The manifest exposes an opt-in DX12 feature and drops the now-unused pollster dependency.

The original upstream MIT license is included for attribution alongside the Apache-2.0 terms used for this vendored copy. Both notices concern eframe, not RayKit-specific source.
