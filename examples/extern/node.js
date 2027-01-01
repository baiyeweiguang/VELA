const { Engine } = require('../../javascript')
const engine = new Engine()
engine.register('add', (a, b) => a + b)
const source = `vela! 0.9;
import {println} from "std:io";
extern function add(a,b);
export function main(){println(add(b:22,a:20));}`
const archive = engine.build(source)
for (const input of [source, archive]) {
  const { stdout } = engine.run(input)
  process.stdout.write(stdout)
}
