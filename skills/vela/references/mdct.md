# VELA · Spectral audio

`mdct(data)` snapshots spectra and caches the inverse transform on first use. Its mono [wave](audio.md) accepts local seconds.

## Array layout

| Record | Layout | Meaning |
|---|---|---|
| Data | `[[rate,H,Q],...groups]` | Positive integers for Hz, hop samples and quantization limit |
| Group | `[start,gainDb,frames,bands]` | Frame offset, base gain and optional bands (default empty) |
| Frame | `[offsetDb,...runs]` | Main spectrum gain offset. `[0]` leaves all bins zero |
| Run | `[k,...q]` | Consecutive signed integers −Q to Q from bin k. Disjoint runs in [0,H) |
| Band | `[lo,hi,...points]` | Fill zero bins in [lo,hi) between first and last points. Disjoint bands |
| Point | `[frame,dB]` | Group-relative frame, gain relative to gainDb only. ≥ 1 point, strictly increasing frames |

Indices are nonnegative safe integers, gains finite. Frame i spans one hop each side of `(start+i)*H/rate` seconds. Bin k centers at `(k+.5)*rate/(2*H)` Hz. Coefficient `10**((gainDb+offsetDb)/20)*q*Math.abs(q)/(Q*Q)`.

## Example · Two frames at bin 27

```vela
vela! 0.9;
import {mdct,sample} from "std:audio";
const frames=[[0,[27,9]],[-6,[27,-9]]];
const data=[[16000,512,9],[1,-16,frames]];
const tone=mdct(data);
svg! "0 0 80 40" {
  circle! 40 20 8 fill=#168197;
  sound! $(sample(Array.from({length:Math.round(.096*sampleRate)},(_,n)=>tone(n/sampleRate,n))));
}
```
