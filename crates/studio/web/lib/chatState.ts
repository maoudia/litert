import type { ChatEvent } from "./types";

export interface ChatMsg {
  role: "user" | "assistant";
  text: string;
}

// The reducer state is the message list itself, carrying the turn's busy
// flag and error as extra fields — the view renders and indexes `state`
// directly while the reducer flips the turn status.
export interface ChatState extends Array<ChatMsg> {
  busy: boolean;
  error: string | null;
}

export function initialState(): ChatState {
  const messages: ChatMsg[] = [];
  const state = messages as ChatState;
  state.busy = false;
  state.error = null;
  return state;
}

// Pure reducer: folds one streamed ChatEvent into the chat state. Events
// stamped with another turn belong to an older/abandoned stream and are
// ignored (the returned state is the input untouched). A Token appends to
// the trailing assistant message (starting one if needed) and keeps the
// turn busy; Done ends it; Error ends it and surfaces the message while
// any partial text stays on screen.
export function applyChatEvent(
  state: ChatMsg[],
  event: ChatEvent,
  currentTurn: number | null,
): ChatState {
  if (event.turn !== currentTurn) {
    return state as ChatState;
  }
  const messages = state.slice();
  let busy = false;
  let error: string | null = null;
  if (event.kind === "token") {
    const last = messages[messages.length - 1];
    if (last?.role === "assistant") {
      messages[messages.length - 1] = { ...last, text: last.text + event.text };
    } else {
      messages.push({ role: "assistant", text: event.text });
    }
    busy = true;
  } else if (event.kind === "error") {
    // Partial text stays in `messages` on purpose: the cut-off reply
    // enters the next send's history for continuity (M4 decision point).
    error = event.message;
  }
  const next = messages as ChatState;
  next.busy = busy;
  next.error = error;
  return next;
}