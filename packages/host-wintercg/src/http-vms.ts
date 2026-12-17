export function httpVmCount(raw: unknown): 1 | 2 {
  if (raw === undefined || raw === "1") return 1;
  if (raw === "2") return 2;
  throw new RangeError("RAILWORK_HTTP_VMS must be 1 or 2");
}

export function httpVmRoutes(raw: unknown, count: 1 | 2): ReadonlySet<string> {
  if (count === 1) return new Set();
  if (typeof raw !== "string" || raw.length > 4096) throw new RangeError("Two VMs require RAILWORK_HTTP_VM_ROUTES");
  const routes = raw.split(",").map((entry) => entry.trim());
  if (routes.length > 32 || routes.some((route) => !/^(GET|HEAD) \/[^\s?#,]*$/.test(route))) {
    throw new RangeError("RAILWORK_HTTP_VM_ROUTES requires exact GET or HEAD paths");
  }
  return new Set(routes);
}

/** A dedicated Ruby guest for explicitly selected reads, with no shared wait queue. */
export function createHttpVmLanes<T>(create: (primary: boolean) => Promise<T>, size: 1 | 2) {
  let primary: Promise<T> | undefined;
  let reads: Promise<T> | undefined;
  const main = () => primary ??= Promise.resolve().then(() => create(true)).catch((error) => {
    primary = undefined;
    throw error;
  });
  const read = () => size === 1 ? main() : reads ??= Promise.resolve().then(() => create(false)).catch((error) => {
    reads = undefined;
    throw error;
  });
  const run = async <R>(guest: () => Promise<T>, fn: (guest: T) => R | Promise<R>, signal?: AbortSignal) => {
    signal?.throwIfAborted();
    const host = await guest();
    signal?.throwIfAborted();
    return fn(host);
  };
  return {
    http<R>(fn: (guest: T) => R | Promise<R>, signal?: AbortSignal) { return run(read, fn, signal); },
    primary<R>(fn: (guest: T) => R | Promise<R>, signal?: AbortSignal) { return run(main, fn, signal); },
    background<R>(fn: (guest: T) => R | Promise<R>) { return run(main, fn); },
  };
}
