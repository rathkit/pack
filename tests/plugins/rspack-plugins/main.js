import { which } from './a.js';
import * as gone from './ignored.js';
console.log(MODE_NAME, which, provided('x'), 'here' in gone, globalThis.BANNER);
