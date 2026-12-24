// Checks every host call against `hostContract.ts`, which is generated from
// Rust. A renamed command, argument, field, or variant fails `npm run check`.

import type { JsonValue } from "./api";
import type { HostCommands, HostEvents } from "./hostContract";

type Same<A, B> =
  (<T>() => T extends A ? 1 : 2) extends (<T>() => T extends B ? 1 : 2) ? true : false;

/** `T` with every field required, at any depth. */
type Fields<T> = JsonValue extends T
  ? JsonValue
  : T extends readonly (infer Item)[]
    ? Fields<Item>[]
    : T extends object
      ? { [Name in keyof T]-?: Fields<Exclude<T[Name], undefined>> }
      : T;

/** Whether `Local` lists exactly what `Rust` sends. It may call a field
 * optional that Rust always sends, but not the reverse. */
export type Describes<Local, Rust> =
  Same<Fields<Local>, Fields<Rust>> extends true ? (Rust extends Local ? true : false) : false;

type Call<Name, Args> = {} extends Args ? [command: Name, args?: Args] : [command: Name, args: Args];

type Matching<T> = {
  [Name in keyof HostCommands]: Describes<T, HostCommands[Name]["result"]> extends true
    ? Call<Name, HostCommands[Name]["args"]>
    : never;
}[keyof HostCommands];

/** `invokeHost<T>(...)` accepts only commands whose result `T` describes. */
export type HostCall<T> = unknown extends T
  ? [command: keyof HostCommands, args?: Record<string, unknown>]
  : [Matching<T>] extends [never]
    ? [mismatch: "No command in hostContract.ts returns this type", ...never[]]
    : Matching<T>;

/** Arguments of a command that also streams `TEvent`. The transport supplies
 * `requestId`, so callers leave it out. */
export type HostProgressArgs<Name extends keyof HostCommands, T, TEvent> = unknown extends T
  ? Record<string, unknown>
  : HostCommands[Name] extends { args: infer Args; result: infer Result; progress: infer Progress }
    ? [Describes<T, Result>, Describes<TEvent, Progress>] extends [true, true]
      ? Omit<Args, "requestId">
      : never
    : never;

/** Host events whose payload `T` describes. */
export type HostEventName<T> = unknown extends T
  ? string
  : {
      [Name in keyof HostEvents]: Describes<T, HostEvents[Name]> extends true ? Name : never;
    }[keyof HostEvents];
