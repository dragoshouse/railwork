# Cryptography boundary

Railwork provides a subset of Ruby OpenSSL, not a full OpenSSL installation or a certification. The existing bridge uses platform Web Crypto at request time for SHA-256/512, HMAC-SHA256, AES-256-GCM, PBKDF2-SHA256, and RSASSA-PKCS1-v1_5 with SHA-256. Compatibility algorithms and locally implemented operations are provided by the RustCrypto dependencies already used by the runtime. Use authenticated encryption for new designs. Do not use SHA-1, MD5, or unauthenticated CBC for new protocols.

A custom WinterCG host may provide an audited, Web Crypto-compatible implementation when constructing its host:

```ts
import { createRailworkHost } from "@railwork/host-wintercg";

const host = await createRailworkHost(compiledModule, {
  crypto: globalThis.crypto,
});
```

The default is the host's Web Crypto implementation. The same option works for an API using encrypted sessions and a different API validating signed webhook events. Set it in trusted worker startup code; do not pick providers from request metadata. There is no fallback on provider failure. Signing is limited to the existing Web Crypto key formats and bridge, not an interface for external HSM key handles. Additional formats and specialized codecs live in application gems. Do not log keys, passwords, signatures supplied by users, or plaintext from a crypto operation.

Request-time randomness comes from Web Crypto (or the OS in native builds); the host splits requests into the [W3C-specified 65,536-byte call limit](https://www.w3.org/TR/webcrypto-1/#Crypto-method-getRandomValues). The Ruby interface caps a request at 1 MiB. Nonempty Ruby crypto-random requests fail during Wizer preload. Generate secrets and session tokens after startup; an isolate snapshot is not a source of entropy. The VM's internal deterministic bootstrap stub is not an application entropy source.

Run deterministic vectors and host quota tests:

```sh
cargo test --locked -p railwork-core --lib ext::openssl::tests
pnpm --filter @railwork/host-wintercg build
node --test packages/host-wintercg/test/random.test.mjs
```
