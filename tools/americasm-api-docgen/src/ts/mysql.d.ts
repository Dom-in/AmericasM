// The `MySQL` table that `@americasm-mysql/lib/MySQL.lua` adds to server scripts.

/** A list for `?`, or values by name for `@name` and `:name`. */
type AmericasmMySqlParams = any[] | Record<string, any>;

/** Runs a query and passes its result on at a later tick, or waits for it with `await`. */
interface AmericasmMySqlCall<Query, Result> {
  (this: void, query: Query, callback?: (this: void, result: Result) => void): void;
  (
    this: void,
    query: Query,
    params: AmericasmMySqlParams | undefined,
    callback?: (this: void, result: Result) => void
  ): void;
  /** Call it inside a thread or an event handler. */
  await(this: void, query: Query, params?: AmericasmMySqlParams): Result;
}

type AmericasmMySqlStatement =
  string | { query: string; values?: AmericasmMySqlParams } | [string, AmericasmMySqlParams?];

interface AmericasmMySqlLibrary {
  /** The rows of a SELECT, or what a write changed. */
  readonly query: AmericasmMySqlCall<string, any>;
  readonly execute: AmericasmMySqlCall<string, any>;
  readonly rawExecute: AmericasmMySqlCall<string, any>;
  /** The first row. */
  readonly single: AmericasmMySqlCall<string, AmericasmDbRow | undefined>;
  /** The first column of the first row. */
  readonly scalar: AmericasmMySqlCall<string, any>;
  /** The id of the new row. */
  readonly insert: AmericasmMySqlCall<string, number>;
  /** The number of rows that changed. */
  readonly update: AmericasmMySqlCall<string, number>;
  readonly prepare: AmericasmMySqlCall<string, any>;
  /** Every statement takes effect, or none does. */
  readonly transaction: AmericasmMySqlCall<AmericasmMySqlStatement[], boolean>;
  /** Runs `callback` once the database is ready. */
  ready(this: void, callback: (this: void) => void): void;
  onError(this: void, callback: (this: void, message: string) => void): void;
  isReady(this: void): boolean;
  getState(this: void): LuaMultiReturn<[state: string, message: string | undefined]>;
  getLastError(this: void): string | undefined;
  awaitConnection(this: void): LuaMultiReturn<[isReady: boolean, message: string | undefined]>;
  readonly Async: Record<string, (this: void, ...args: any[]) => void>;
  readonly Sync: Record<string, (this: void, ...args: any[]) => any>;
}

declare const MySQL: AmericasmMySqlLibrary;
