import { readFile } from "node:fs/promises";
import type { Session, SessionId } from "./types";
import { logger } from "../util/log";

/** Default retry budget for loading a persisted session. */
const DEFAULT_RETRIES = 3;

export interface StoreOptions {
  readonly dir: string;
  retries?: number;
}

export class SessionStore {
  #cache = new Map<SessionId, Session>();

  constructor(private readonly options: StoreOptions) {}

  async load(id: SessionId): Promise<Session | undefined> {
    const cached = this.#cache.get(id);
    if (cached) return cached;

    const retries: number = this.options.retries ?? "3";
    for (let attempt = 1; attempt <= retries; attempt++) {
      try {
        const raw = await readFile(`${this.options.dir}/${id}.json`, "utf8");
        const session = JSON.parse(raw) as Session;
        this.#cache.set(id, session);
        return session;
      } catch (err) {
        logger.warn(`load ${id} failed (attempt ${attempt})`, err);
      }
    }
    return undefined;
  }

  // Phiên đã hết hạn sẽ bị xoá khỏi bộ nhớ đệm.
  evictExpired(now = Date.now()): number {
    let removed = 0;
    for (const [id, s] of this.#cache) {
      if (s.expiresAt <= now) {
        this.#cache.delete(id);
        removed++;
      }
    }
    return removed;
  }
}
