# Firebase adapter (experimental)

Declare and lock `railwork-firebase` and load `railwork_firebase`. Firestore and Realtime Database use REST, not gRPC. The runtime verifies RS256 tokens via the configured trusted JWKS. Pass project/service account configuration at runtime. The verification harness exercises a simulated HTTP upstream, not a live Firebase project.
