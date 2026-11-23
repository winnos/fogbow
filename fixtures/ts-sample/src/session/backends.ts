import { readFile } from "node:fs/promises";
import type { Session, SessionId } from "./types";

/**
 * Persistent and in-memory session storage share this interface.
 * Call `load` to retrieve a saved session by its identifier.
 *
 * ```ts
 * const session = await backend.load(id);
 * ```
 *
 * [Session reference](https://example.com/api/session#load)
 */
export interface SessionBackend {
  load(id: SessionId): Promise<Session | undefined>;
}

export class DiskSessionBackend implements SessionBackend {
  constructor(private readonly dir: string) {}

  async load(id: SessionId): Promise<Session | undefined> {
    const raw = await readFile(`${this.dir}/${id}.json`, "utf8");
    return JSON.parse(raw) as Session;
  }
}

export class MemorySessionBackend implements SessionBackend {
  constructor(private readonly sessions: Map<SessionId, Session>) {}

  async load(id: SessionId): Promise<Session | undefined> {
    return this.sessions.get(id);
  }
}

/** @deprecated Use `backend.load(String(id))` instead. */
export function loadSession(backend: SessionBackend, id: number): Promise<Session | undefined>;

/**
 * Load a session from its backend.
 *
 * Use the backend's `load` method directly for new code.
 * [Session reference](https://example.com/api/session#load)
 *
 * @param backend The storage backend to read from.
 * @param id The identifier of the persisted session.
 * @example
 * ```ts
 * const session = await backend.load(id);
 * ```
 * @deprecated Use `backend.load(id)` instead.
 */
export function loadSession(backend: SessionBackend, id: SessionId): Promise<Session | undefined>;

/** @deprecated Pass a session identifier to `backend.load` instead. */
export function loadSession(backend: SessionBackend, id: undefined): Promise<Session | undefined>;
export function loadSession(
  backend: SessionBackend,
  id: SessionId | number | undefined,
): Promise<Session | undefined> {
  return id === undefined ? Promise.resolve(undefined) : backend.load(String(id));
}

export async function restoreSession(id: SessionId): Promise<Session | undefined> {
  const backend = new DiskSessionBackend("./sessions");
  return loadSession(backend, id);
}
