# `std:audio` · 音频标准库

[English](std-audio.md) · **简体中文**

[波形参数与状态](#波形参数与状态) · [信号源与单位](#信号源与单位) · [包络与组合](#包络与组合) · [滤波与效果](#滤波与效果) · [MDCT 波形](#mdct-波形)

用 `std:audio` 构造和处理波形。先将波形转换为 PCM 音源，再用 [`sound!`](spec_CN.md#10-声音事件) 指定起点。参见[音画导出](usage_CN.md#音画导出)。

下面的三个圆按顺序放大并发声。横坐标决定左右声像，每个音符与对应的圆共用起点 `at`。画面读取全局秒数 `time`，波形函数接收从本次发声开始算起的秒数。

```vela
vela! 0.9;
import {sample,sine,fade,gain,pan} from "std:audio";
duration! 800ms;
svg! "0 0 160 40" {
  for(const [at,x,f] of [[0,20,440hz],[.3,80,554hz],[.6,140,660hz]]){
    const r=keyframes(time-at,[[0,5],[.02,14],[.2,5]]);
    circle! $x 20 $r fill=#168197;
    const note=fade(gain(sine(f),-16db),.2);
    const stereo=pan(note,x/80-1);
    sound! $(sample(Array.from({length:Math.round(.2*sampleRate)},(_,n)=>stereo(n/sampleRate,n)))) begin=$at;
  }
}
```

## PCM 音源

[信标组件](../examples/beacon/parts.vela)用 `start+i` 定位源采样帧。即使先读后半段，短音的相位和衰减也与从头读取一致。`sound! $ping begin=$at;` 与光环使用同一个起点。可按[导出步骤](usage_CN.md#双立方体信标)检查声画同步。

`sound! $source;` 读取音源的正整数采样率 `sampleRate`、声道数 `channels`（1 或 2）、正整数采样帧数 `frames` 和方法 `read(start,count)`。方法须能按任意顺序读取源采样帧区间 `[start,start+count)`，返回恰好 `count*channels` 个有限 Float32 值。双声道按左、右顺序交错。普通模块可用 `float32(array)` 构造这种只读缓冲区。

`read(path)` 和 `sample(...)` 也提供这一协议。不同采样率之间使用线性插值。

```vela
vela! 0.9;
import {float32} from "std:audio";
function read(start,count) {
    const out=[];
    for(let i=0;i<count;i++) out.push(start+i===0?.25:0);
    return float32(out);
}
const source={sampleRate:48000,channels:1,frames:4800,read:read};
svg! { sound! $source begin=500ms; }
```

## 导入配音

`std:audio` 的 `read(path)` 将已有 WAV 录音读为可调用的 `sample` 波形。[项目图片的路径规则](std-image_CN.md)同样适用。录音或文字转语音由外部工具完成。

```text
vela! 0.9;
import {read} from "std:audio";
const line=read("./voice.wav");
svg! { sound! $line begin=1s; }
```

支持单声道和双声道 RIFF/WAVE，编码为 8、16、24、32 位整数 PCM 或有限值 IEEE float32。编译器解码为 float32，按输出采样率线性插值，越界时返回静音。`sample` 和 `read` 的结果均提供 `.sampleRate`、`.channels`、`.frames` 和 `.duration`（秒）。单份录音受导出字节数和音频帧数预算约束。替换录音后，依赖它的采样缓存自动失效。清单的 `audio_files` 记录文件摘要和音频参数。

## 波形参数与状态

表中 `w` 表示[波形函数](spec_CN.md#102-波形采样)，可以是手写回调或库函数生成的波形。除 `noise` 外，下列函数均返回波形函数。构造波形时固定参数和输入数据，手写回调在采样时求值。所有时间参数用秒，频率用 Hz，数值须有限。表达式中的 `250ms` 等于 `0.25`，`2s` 等于 `2`。等号后为参数默认值。

**动态参数**　振荡器频率 `freq`、占空比 `duty`、增益 `value`、声像 `p`、滤波器频率 `f` 和品质因数 `q` 均可传数值或单声道函数 `(s,n)=>数值`，构造时检查常量，采样时逐帧检查回调结果。例如 `sine(s=>440+8*Math.sin(32*s))` 产生颤音，`lowpass(saw(110),envelope([[0,3000],[.2,500]]))` 在 0.2 秒内逐渐滤去高频。

**状态与声道**　每个 `sound!` 事件从头运行标准库的振荡器、滤波器和延迟线。在同一组合中多次引用同一个标准库波形，例如 `stereo(w,w)`，每帧只计算一次该波形。手写回调的捕获状态会在[同一事件](spec_CN.md#102-波形采样)的采样点之间保留，后续事件从各自声明时的值开始。把同一个手写回调分别用作两个输入时，每帧调用两次。除特别说明外，处理器保留输入声道数。淡出、延迟和混响都不会延长事件，保留尾音时须给 `sound!` 留出相应时长。

**直接取样**　固定频率的振荡器、`envelope`、`sample` 等可按局部秒数直接取值，例如 `sine(1)(.25)` 返回 1。动态频率的振荡器、粉红噪声、滤波器、延迟和混响，以及包含这些处理步骤的波形都依赖先前样本。直接调用时须从 `n=0` 开始按顺序传入 `s=n/sampleRate`，可省略第二个参数 `n`。再次从 0 开始可重新采样。事件内外直接取样的状态相互独立。

## 信号源与单位

频率和增益可直接写成 [`440hz`、`.5amp`、`-6db`](spec_CN.md#41-基本值)。`0db` 表示原音量，`-6db` 约为一半振幅。MIDI 音符 `m` 的频率为 `440hz*2**((m-69)/12)`。MDCT 数据中的分贝字段直接填数值，如 `-6`。

| 函数 | 结果 |
| --- | --- |
| `sine(freq)`、`saw(freq)`、`square(freq,duty=.5)`、`triangle(freq)` | 单声道正弦波、锯齿波、脉冲波、三角波。相位以周为单位，从 0 开始。固定频率时相位为 `s*freq`，频率由函数给出时每帧累加 `freq/sampleRate`。`0≤freq≤sampleRate/2`，`0<duty<1`。锯齿波和脉冲波用 PolyBLEP 平滑跳变，三角波用 PolyBLAMP 平滑折角 |
| `noise(n,seed=0)` | 返回单个确定性噪声值，范围为 [−1,1)。`n` 和 `seed` 为 0 至 9007199254740991 的整数。取该种子对应的 SplitMix64 序列第 `n+1` 个值，乘 2 再减 1。独立于 `Math.random()` 和 `seed!` |
| `white(seed=0)`、`pink(seed=0)` | 单声道白噪声、粉红噪声，种子范围同 `noise`。白噪声第 `n` 个样本等于 `noise(n,seed)`，粉红噪声叠加以不同速率更新的噪声 |
| `sample(data,rate=sampleRate,channels=1)` | 复制非空 PCM。普通数组传单声道数值或双声道 `[左,右]` 数对。仅 浮点类型化数组支持 `channels`（1 为单声道，2 为双声道，左右交错且须成对）。`rate` 为正安全整数。采样率相同时逐帧读取，否则在 `s*rate` 处线性插值，越界样本取 0 |
| `mdct(data)` | 解码分组频谱，见[MDCT 波形](#mdct-波形) |

## 包络与组合

| 函数 | 结果 |
| --- | --- |
| `fade(w,d,a=.005,r=.02)` | 在时长 `d>0` 内线性淡入 `a` 秒、淡出 `r` 秒。两段重叠时取较小增益。两者均非负，0 表示跳过该段，区间外静音 |
| `envelope(points)` | 按非空的 `[[秒,值],...]` 控制点线性插值，返回单声道包络。构造时复制控制点。时间非负且严格递增，区间外保持最近端点值 |
| `gain(w,value)` | 各声道乘以线性振幅倍率 `value` |
| `mix(...waves)` | 将一个或多个波形按传入顺序逐声道相加，不做归一化。含双声道波形时，单声道值同时加到左右声道 |
| `pan(w,p)` | 将单声道波形按等功率分配给左右声道，增益分别为 `sqrt((1-p)/2)` 和 `sqrt((1+p)/2)`。−1 为最左，0 为中央，1 为最右 |
| `stereo(left,right)` | 两个单声道波形分别作为左右声道 |

## 滤波与效果

| 函数 | 处理方式 |
| --- | --- |
| `lowpass(w,f,q=.707)`、`highpass(w,f,q=.707)`、`bandpass(w,f,q=1)`、`notch(w,f,q=1)` | 低通、高通、带通、陷波。用二阶状态变量滤波器分别处理各声道。`0<f<sampleRate/2`，`0.001≤q≤1000` |
| `delay(w,time,feedback=0,mix=.5)` | 延迟 `0<time≤10` 秒，就近取整到至少一个样本，反馈系数在 (−1,1)。`mix` 为 [0,1] 内的湿声占比，0 只输出原声，1 只输出延迟声 |
| `reverb(w,decay=1.5,mix=.25)` | 四条并联反馈延迟线产生混响。衰减 60 dB 的时间满足 `0<decay≤60`，`mix` 同 `delay` |

## MDCT 波形

从 `std:audio` 导入的 `mdct(data)` 在调用时校验并固定频谱数据，返回可复用的单声道波形函数。此后修改输入数组不影响返回值。首次读取有效范围内的波形时执行逆变换并缓存结果，画面中的直接调用也可读取波形。声轨、开始时间和持续时间由 `sound!` 指定。

```vela
vela! 0.9;
import {mdct,sample} from "std:audio";
const frames=[-9,0,-12].map(d=>[d,[27,9,-9]]);
const bands=[[92,104,[0,-24],[2,-48]]];
const voiceData=[
  [16000,512,9],
  [1,-12,frames,bands],
  [6,-18,frames]
];
const voice=mdct(voiceData);
svg! { sound! $(sample(Array.from({length:Math.round(.288*sampleRate)},(_,n)=>voice(n/sampleRate,n)))) begin=1s; }
```

### 频谱数据

`data` 是数组 `[[rate,hop,quant],...groups]`。首项的三个数均为正整数，依次为源采样率（Hz）、相邻帧中心相隔的源样本数和量化系数的绝对值上限。下文的帧均指频谱帧，编号从 0 开始。记 `H=hop`，第 `m` 帧的中心在事件开始后 `m*H/rate` 秒，窗长为 `2*H` 个源样本。

| 数据 | 数组 | 含义 |
| --- | --- | --- |
| 组 | `[start,gainDb,frames,bands]` | 从事件内第 `start` 帧开始，共用基础增益 `gainDb`。组长由数据决定，末项 `bands` 可省略，默认为 `[]` |
| 帧 | `[gainOffsetDb,...runs]` | `frames[i]` 对应第 `start+i` 帧。帧增益偏移只作用于本帧的主频谱。`[0]` 占一帧，主频谱全零 |
| 连续频点 | `[k,...q]` | 从频点 `k` 起依次写入一个或多个有符号整数，每项在 `[-quant,quant]` 内。未写入的频点为 0 |
| 噪声频带 | `[lo,hi,...points]` | 在频点区间 `[lo,hi)` 内给主频谱系数为 0 的频点填入噪声 |
| 控制点 | `[i,db]` | 相对组起点的帧号和相对组基础增益的分贝值。每个频带至少一个控制点，帧号严格递增 |

例中每帧间隔 32 ms。`[27,9,-9]` 分别将频点 27 和 28 设为 9 和 −9。两组复用相同的三帧，第二组晚 160 ms，主频谱低 6 dB，省略噪声频带。

`groups`、`frames`、`bands` 依次为组、帧和噪声频带的列表，均可为空。帧号和频点下标为非负整数。每帧有 `H` 个频点，同帧的连续频点段不得越界或重叠。频带满足 `0≤lo<hi≤H`，同组的噪声频带互不重叠。

所有分贝值、组增益与偏移相加后的分贝值、换算后的增益及同帧同频点的合计系数均须有限。整数的绝对值不得超过 9007199254740991，包括绝对帧号 `start+i` 和噪声序号 `m*H+k`。结构、类型或范围不合法时报 `E_TYPE`。窗长受数组长度预算限制。

### 解码

**系数**　频点 `k` 的中心频率为 `(k+0.5)*rate/(2*H)` Hz。令 `G(d)=10**(d/20)`。量化值 `q` 对应的主频谱系数为

```text
G(gainDb + gainOffsetDb) × q × |q| / quant²
```

**噪声**　频带在首尾控制点之间按帧号对分贝值线性插值，区间外不填充。频带可以延伸到 `frames` 末尾之后，缺少的帧按 `[0]` 处理。设插值结果为 `d`，对该频带内待填充的各频点取 `noise(m*H+k,42)`，将这组数等比缩放到平方和的平方根等于 `G(gainDb+d)`。全零时保持为零。

**合成**　各组独立计算主频谱和噪声。先按绝对帧号 `m` 和频点 `k` 合计各组系数，得到 `a[m,k]`，再对该帧做逆变换。将下式的值加到源样本 `(m−1)H+r`，其中 `0≤r<2H`，舍去负下标。组边界不截断窗口。

```text
w(r) = sin(π(r+0.5)/(2H))
x(r) = w(r) × Σₖ a[m,k] cos(π(r+0.5+H/2)(k+0.5)/H)
```

返回的函数只读取第一个参数 `s`，即有限的局部秒数。负时间返回 0。其余时间对应源样本位置 `s*rate`，非整数位置在相邻样本间线性插值，没有贡献的样本取 0。`sound!` 仍按 `sampleRate` 取样，超出事件时长的部分舍去。
