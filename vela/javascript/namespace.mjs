// A static namespace import also works for modules with a function named "then".
// A direct dynamic import would invoke that export while resolving its promise.
import * as namespace from "vela:module";
export { namespace };
