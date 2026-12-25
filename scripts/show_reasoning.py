"""Make `litert-lm serve` send the model's reasoning, not only count it.

It streams it as `reasoning_content`, which LMKit Studio unfolds under
"Thought for N tokens". Run it with the venv's Python after every install or
upgrade of litert-lm; it does nothing the second time.
"""

import pathlib
import sys

import litert_lm_cli

SERVE = pathlib.Path(litert_lm_cli.__path__[0]) / "commands" / "serve"

COUNT = """        if chunk.channels:
          reasoning_tokens += 1
"""
SEND = """          if hasattr(formatter, "format_reasoning_delta"):
            self.wfile.write(
                formatter.format_reasoning_delta("".join(chunk.channels.values()))
            )
            self.wfile.flush()
"""
METHOD = """  def format_reasoning_delta(self, thought: str) -> bytes:
    return openai_common.sse_data(
        openai_common.dump_json(
            self._make_payload([{
                "index": 0,
                "delta": {"reasoning_content": thought},
                "finish_reason": None,
            }])
        )
    )

"""
BEFORE = "  def format_tool_call_delta("

PATCHES = [
    ("openai_handler.py", COUNT, COUNT + SEND),
    ("openai_chat_completions.py", BEFORE, METHOD + BEFORE),
]


def main():
    changes = []
    for name, old, new in PATCHES:
        path = SERVE / name
        text = path.read_text(encoding="utf-8")
        if new in text:
            continue
        if text.count(old) != 1:
            sys.exit(f"{path} is not the server this patch knows; nothing changed")
        changes.append((path, text.replace(old, new)))
    for path, text in changes:
        path.write_text(text, encoding="utf-8")
        print(f"patched {path}")


main()
