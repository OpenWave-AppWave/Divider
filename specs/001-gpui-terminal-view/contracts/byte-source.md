# Contract: the byte-source seam

Every pane gets its bytes through one interface, ported from gpui-cn
(`crates/divider-desktop/src/terminal/engine.rs`). The engine calls it on the terminal's owner
thread; nothing here touches GPUI.

```rust
pub trait ByteSource: Send + 'static {
    /// Start producing output into `sink` at `viewport`; return the input handle.
    fn start(self: Box<Self>, sink: ByteSink, viewport: Viewport) -> io::Result<Box<dyn ByteHandle>>;
}

pub trait ByteHandle: Send {
    /// Write program input without blocking; return how much was taken. When short, the
    /// source calls `ByteSink::writable` once more fits and the engine writes the rest first.
    fn write(&self, bytes: &[u8]) -> io::Result<usize>;
    /// The grid changed (cols, rows, cell pixels).
    fn resize(&self, viewport: Viewport) -> io::Result<()>;
    /// Whether the program ended, and how.
    fn try_wait(&self) -> io::Result<Option<ExitStatus>>;
    /// Stop the program and release the source.
    fn close(&self);
    /// The foreground process, if known (default: none).
    fn foreground(&self) -> Option<ForegroundProcess> { None }
}
```

`ByteSink` (engine side): `output(&[u8]) -> bool` (false once closing; never blocks),
`wait_for_room()` (a reading thread calls it before each read; at most 1 MB waits for the
parser), `writable()`, `exited(ExitStatus)`.

Implementations in this spec:

- `replay::ReplaySource` — reads a workload file on its own thread; raw files stream as fast
  as `wait_for_room` allows, asciicast files sleep until each event's timestamp. Input is
  dropped, resize ignored. Reports `ExitStatus { code: 0 }` after the last byte.
- `terminal::LocalPty` — local program in ConPTY (portable-pty), job object for the tree.

Spec 002 adapter (later, thin): `start` attaches through `divider-client`, writes the attach
snapshot bytes to the sink, then each live chunk in order; `write` → client input,
`resize` → client resize, connection state → `try_wait`/status. No other changes are needed in
the view.
