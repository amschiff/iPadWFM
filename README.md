# iPad Wi-Fi Meter

Unzip the Mac download and open **iPad Wi-Fi Meter.app**. Connect the unlocked iPad by USB and approve Trust in Finder and on the iPad if prompted. Keep the Mac awake during a measurement.

The app opens its own AppKit window. The View menu provides paging, row selection, remote addresses, and Back to Processes. The application menu includes About and Quit (Command-Q). Space cycles through pages. The up and down arrows select a process, Return shows its remote IP addresses, and Escape returns to the process list. Browsing holds the row order while counts continue updating. Returning to page one with Space resumes ranking. Control-C or closing the window quits. A connection error stays visible.

Bytes include local Wi-Fi. Reverse DNS runs on the Mac in the background for visible IP addresses. A dash means no name was found. Unknown-direction bytes are assigned to a peer once the I/O flag can be identified. Totals include unattributed processes, ambiguous directions and non-IP frames. After 4,096 distinct endpoint-pair/flag combinations for a process, additional combinations are grouped in the other bucket. This meter keeps its counters and DNS cache in memory for this run. It writes no history or packet captures.

## Terminal and source builds

To run in an existing shell, execute the file inside the app:

    "/path/to/iPad Wi-Fi Meter.app/Contents/MacOS/iPad Wi-Fi Meter" --cli

Control-C returns to that shell and leaves final totals visible.

On a Mac with Rust and Apple build tools:

    cargo test --locked
    cargo build --locked --release

To build the Finder bundle for the local architecture, run ./build-app.sh. The distributed binary contains Intel and Apple Silicon slices targeting macOS 12 or newer. Developer ID signing and notarization are deferred.
