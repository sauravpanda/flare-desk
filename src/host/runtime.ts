import { chat } from "../api";
import type { Runtime, RuntimeEvent, Submit } from "./contract";
export class FlareHttpRuntime implements Runtime {
  capabilities = {
    version: 1,
    provider: "flare-http",
    incremental: false,
    cancellation: "client-disconnect-only" as const,
    contextTokens: null,
    tools: false,
  };
  generate(
    input: Submit,
    signal: AbortSignal,
    emit: (event: RuntimeEvent) => void,
  ) {
    return chat(
      input.settings,
      input.conversation.messages,
      signal,
      (text) => emit({ type: "text", text }),
      (request) => emit({ type: "tool-request", request }),
      () => emit({ type: "cut-off" }),
    );
  }
}
export class FakeRuntime implements Runtime {
  capabilities = {
    version: 1,
    provider: "fake-v1",
    incremental: true,
    cancellation: "confirmed" as const,
    contextTokens: 4096,
    tools: false,
  };
  calls = 0;
  constructor(
    private events: RuntimeEvent[],
    private gate: Promise<void> = Promise.resolve(),
    private error?: string,
  ) {}
  async generate(
    _input: Submit,
    signal: AbortSignal,
    emit: (event: RuntimeEvent) => void,
  ) {
    this.calls++;
    await this.gate;
    signal.throwIfAborted();
    for (const event of this.events) {
      signal.throwIfAborted();
      emit(event);
    }
    if (this.error) throw new Error(this.error);
  }
}
