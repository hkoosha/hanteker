### Hanteker
A library to talk to the Hantek 2xx2 handheld oscilloscopes (2C42, 2C72,
2D42, 2D72) over USB: the settings of the scope, captures, the multimeter
and the generator.

```rust
use std::time::Duration;

use hanteker_lib::models::hantek2xx2::Hantek2xx2;

let mut hantek = Hantek2xx2::open(Duration::from_millis(1000))?;
println!("{}", hantek.device_info());
println!("{:?}", hantek.read_scope_settings()?);
let samples = hantek.capture(&[1], 1200)?;
hantek.close()?;
```

The device is claimed from `open` on, until `close` or the drop. Which USB
library it is talked to with is not part of the API.

With the `cli` feature the enums of the settings can be used as values of
clap arguments.

### UI
Both are in the [same repository](https://github.com/hkoosha/hanteker):
- a CLI, [hanteker\_cli](https://crates.io/crates/hanteker_cli)
- a GUI, `hanteker_gui`

Tested with a Hantek 2C72, on Linux and Mac.

### Disclaimer
I take no responsibility if this app breaks your oscilloscope! use at your own risk.
