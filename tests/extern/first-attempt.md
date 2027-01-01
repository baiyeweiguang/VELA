# First attempt

Give the participant only this page, their SDK with its one-page guide, a VELA
compiler and a clean working directory. Keep the test harness and examples out
of view. Record available compiler, runtime and package versions.

Implement two ordinary functions in the assigned host. Register them with an
engine, run this VELA script from source, then run a standalone compiled package
after removing the source. Close the engine. Keep the first program and log
before editing. Include dependency installation and build commands.

```vela
vela! 0.9;
import {println} from "std:io";
extern function difference(a,b);
extern function vertices(count);
export function main(){
    println(difference(b:2,a:9));
    const xyz=vertices(4096);
    println(xyz.length+xyz[0]+xyz[12287]);
}
```

Return a minus b, and one packed Float32 array of XYZ coordinates filled with
0.5 for the requested number of vertices. Both runs should print 7 and 12289
on separate lines. Then omit the registration for difference and capture
the diagnostic. Report the first run result, elapsed time, edits, lines written
and any help needed. Keep source text, conversation and package size separate.
