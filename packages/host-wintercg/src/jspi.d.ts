// Ambient TypeScript declarations for V8 JSPI & WinterCG runtime bindings.
export {};
declare global {
  namespace WebAssembly {
    class Suspending {
      constructor(fn: (...args: any[]) => Promise<any>);
    }
    function promising<T extends (...args: any[]) => any>(
      fn: T,
    ): (...args: Parameters<T>) => Promise<Awaited<ReturnType<T>>>;
  }
}

export interface WinterCGSocket {
  readable: ReadableStream<Uint8Array>;
  writable: WritableStream<Uint8Array>;
  close(): Promise<void> | void;
  startTls?(): WinterCGSocket;
}

export interface RailworkKVBinding {
  get(key: string, type?: "arrayBuffer"): Promise<ArrayBuffer | null>;
  put(key: string, value: ArrayBuffer | Uint8Array | string, opts?: { expirationTtl?: number }): Promise<void>;
  delete(key: string): Promise<void>;
}

export interface RailworkQueueBinding {
  send(message: unknown): Promise<void>;
}

export interface RailworkQueueBatch {
  readonly messages: ReadonlyArray<{ body: unknown; ack(): void; retry(): void }>;
}

export interface RailworkHostOptions {
  tcpConnect?: (host: string, port: number, tls: boolean) => WinterCGSocket | Promise<WinterCGSocket> | null | undefined;
  /** Per-host Web Crypto provider, supplied by trusted host configuration. */
  crypto?: Pick<Crypto, "subtle" | "getRandomValues">;
  telemetry?: import("./telemetry.js").TelemetrySink;
  env?: Record<string, unknown>;
  kv?: RailworkKVBinding;
  localKv?: { maxEntries?: number; maxValueBytes?: number; clock?: () => number };
  queues?: Record<string, RailworkQueueBinding>;
  maxRequestBodyBytes?: number;
  maxResponseBodyBytes?: number;
  maxOutboundBodyBytes?: number;
  maxD1ResponseBytes?: number;
  outboundTimeoutMs?: number;
  localQueueBindings?: readonly string[];
  fetch?: typeof globalThis.fetch;
}
