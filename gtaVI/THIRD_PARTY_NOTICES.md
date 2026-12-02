# Third-party notices

## SixNG

`crates/gta6-recon/src/main.rs` (`street_keys_from`) adapts `crates/sixng-core/src/gamenames.rs` from
[holdmysocks/SixNG](https://github.com/holdmysocks/SixNG/tree/536e9835486b577e07701c3bb0810f5cb125fadd),
licensed under [GPL-3.0](https://www.gnu.org/licenses/gpl-3.0.html). It is combined with PqpNavi under
section 13 of the GNU Affero General Public License, version 3 or later. `crates/gta6-pqpnavi/src/offsets.rs`
takes the names and bits of the road-node flags it uses (`PNF_RailwayCrossing`, `PNF_Roundabout`) from
`crates/sixng-core/src/paths.rs` of the same commit.

## gta6master

`crates/gta6-pqpnavi/src/natives.rs` adapts the vehicle spawn request layout and spawn sequence from
[oakboat/gta6master](https://github.com/oakboat/gta6master) (commit `c274e4d0ee0753a1a52e620675276633a5c7c5b8`).

```
MIT License

Copyright (c) 2026 gta6master contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
