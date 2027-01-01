# `std:3d` · 三维建模标准库

[English](std-3d.md) · **简体中文**

[基本体](#基本体) · [三维曲线](#三维曲线) · [截面与曲面](#截面与曲面) · [投影与向量运算](#投影与向量运算) · [三维渲染](#三维渲染)

通过 `import * as d3 from "std:3d";` 导入相机投影、曲线和网格函数。

将网格与样式组合为记录，提交给显式指定相机的场景。

```vela
vela! 0.9;
import * as d3 from "std:3d";
import {lathe, box} from "std:3d";

const post=lathe([[0,-1],[.32,-1],[.32,-.8],[.2,-.7],[.2,1],[0,1]],16);
svg! "0 0 320 200" {
  d3.scene! camera=$({eye:[3,2,7],light:[-2,5,4]}) {
    for(const x of [-2,0,2]) {
      d3.mesh! $post $({transform:`translate(${x} 0 0)`,fill:"#a54532"});
    }
    d3.mesh! $(box(5,.3,1)) $({transform:"translate(0 1.15 0)",fill:"#dbad68"});
  }
}
```

建模函数返回的 `vertices` 是 XYZ 三元组数组，`faces` 是顶点索引数组的数组。展开整个对象可保留 `edges`，避免描绘剖分产生的内部对角线。使用外部网格时，可在 `mesh` 上提供逐面分组 `groups` 和[纹理坐标](spec_CN.md#98-网格贴图) `uv`。输入坐标和向量使用数值数组，各分量为绝对值不超过 `1e24` 的有限数。长度和基本体的半径为正。分段数为整数，上限为 4096，除另有说明外至少为 3。

## 有序子项

[双信标](../examples/beacon/main.vela) 用 `d3.scene! camera=$left { d3.mesh! $(d3.box(2,2,2)); }` 投影一个网格。普通函数也可以接收 `children` 并返回 `d3.scene(camera,children)`。

`scene([options,] children)` 在根 `svg` 内发射。视图选项与 `d3.scene!` 的命名字段相同。子项数组可包含网格数据，或由 `mesh`、`point`、`line`、`polygon`、`light` 返回的普通对象。每个函数接受一个字段对象和可选的覆盖对象。光源使用 `lights` 的格式。投影时统一应用光照、计算可见性，并保留几何子项的源顺序作为平局依据。

```vela
vela! 0.9;
import {scene,mesh,box} from "std:3d";
svg! "0 0 100 100" {
    const shape=mesh(box(2,2,2),{fill:"#06c"});
    emit! $( scene({eye:[0,0,10],fx:30,fy:30},[shape]));
}
```

## 基本体

下表的基本体以原点为中心，面从外侧看按逆时针排列。等号后为省略参数时采用的默认值。

| 函数 | 几何 |
| --- | --- |
| `box(w=1,h=w,d=w)` | 沿 X、Y、Z 轴的宽、高、深。`box(2)` 为边长 2 的立方体 |
| `sphere(r=1,n=24,m=12)` | 半径 `r`，绕 Y 轴分 `n` 段，从南极到北极分 `m` 段，`m≥2` |
| `cylinder(r=1,h=1,n=24)` | 沿 Y 轴的圆柱，半径 `r`，高 `h`，圆周分 `n` 段，两端封闭 |
| `cone(r=1,h=1,n=24)` | 底面半径 `r`，高 `h`，圆周分 `n` 段，底面封闭，锥尖在 Y 轴正向 |
| `torus(R=1,r=.25,n=36,m=16)` | 主环在 XZ 平面，主半径 `R` 大于管半径 `r`。沿主环分 `n` 段，管截面分 `m` 段 |
| `icosahedron(edge=2)` | 边长为 `edge` 的正二十面体 |

## 三维曲线

`bezier(points)` 用 3 或 4 个 XYZ 控制点构造二次或三次贝塞尔曲线。`catmullRom(points,closed=false)` 用至少两个 XYZ 点构造经过各点的向心 Catmull–Rom 样条，相邻点不能重合。`closed` 为布尔值，闭合时可在末尾重复首点，去掉该重复点后至少保留三个点。

曲线对象不可变，在构造时复制控制点，长度须为正。以下 `u` 均为 [0,1] 内的弧长比例，弧长通过数值积分近似。闭合曲线的 `u=1` 和 `u=0` 取相同的点、切线和坐标系。

| 方法 | 返回值 |
| --- | --- |
| `c.getLength()` | 曲线总长 |
| `c.getPointAt(u)`、`c.getTangentAt(u)` | XYZ 位置或单位切向量 |
| `c.getFrameAt(u)` | 三维矩阵，局部原点在曲线上，正 Z 轴沿切线，X、Y 轴沿曲线平行移动，闭合时校正接缝扭转 |
| `c.getSpacedPoints(n)` | 按弧长等分为 n 段的 `n+1` 个点，含首尾，`n` 为 1 至 4096 的整数 |

```vela
vela! 0.9;
import * as d3 from "std:3d";
import {bezier,box} from "std:3d";
duration! 3s;
const rail=bezier([[-3,-1,0],[0,3,1],[3,-1,0]]);
svg! "0 0 320 180" {
  d3.scene! camera=$({light:[-1,2,3]}) {
    emit! $({kind:"polyline",points:rail.getSpacedPoints(48),stroke:"#627890"});
    d3.mesh! $(box(.4,.4,.8)) $({transform:rail.getFrameAt(timeline(time,3).progress),fill:"#df8732"});
  }
}
```

## 截面与曲面

- `extrude(profile,depth)` 从 `z=0` 拉伸到 `z=depth`，生成两个端盖和侧面。`profile` 可以是一个 `[x,y]` 点列或多个这样的点列，每环至少三个不同点，Y 向上，自动闭合，允许末尾重复首点。也可传入 SVG 路径字符串或 `Path2D`，每条子路径都须用 `Z` 或 `z` 闭合。转换路径时 Y 取反，每段贝塞尔曲线或非退化圆弧按参数等分为 16 段折线。支持凹轮廓，多环按奇偶规则形成孔洞。轮廓不能自交、相交、相切或折返重叠。
- `lathe(profile,n=32)` 将至少两个 `[r,y]` 点构成的折线绕 Y 轴旋转一周。每一圈从 `[r,y,0]` 向 Z 正向取样。半径 `r` 非负，相邻点不能重合或都在轴上。端点半径为零时收拢到轴上，非零时端口敞开。末尾重复首点则闭合截面，闭合截面至少三个不同点。
- `loft(rings)` 依次连接至少两个 XYZ 截面环的对应顶点，不封端盖。各环点数相同且至少为 3，首点和绕序应相互对应，每环自动闭合，不重复首点。
- `sweep(radius,path,n=16)` 沿 XYZ 折线扫出半径为 `radius` 的圆管，`n` 为圆周分段数。`sweep(profile,path)` 改用面积非零的二维截面，至少三个点，自动闭合。截面垂直于路径切线，沿路径按平行移动确定朝向。路径至少两个点，相邻点不能重合，不能原路折返。开放路径不封端盖。末尾重复首点时路径闭合，至少三个不同点。两种写法的 `path` 都可直接传曲线对象，等价于传 `path.getSpacedPoints(64)`。
- `surface(fn,nu,nv,options={})` 在单位正方形上取样。依次令 `v=j/nv`，每行从左至右令 `u=i/nu`，调用 `fn(u,v)` 并复制其返回的 `[x,y,z]`。正面朝向为 u 方向与 v 方向的叉积。两个方向默认各至少 1 段，采样包含 0 和 1。布尔选项 `closedU`、`closedV` 默认为 `false`。闭合方向至少 3 段，跳过参数 1，将最后一列或行连回首列或首行。

`loft`、`sweep`、`surface` 生成网格时会拆分非平面或凹的四边形，内部对角线不参与描边。避免相邻采样点重合或网格单元退化。

## 投影与向量运算

| 函数 | 返回值 |
| --- | --- |
| `dot(a,b)` | 两个三分量向量的点积 |
| `cross(a,b)` | 按右手定则计算的叉积 |
| `normalize(v)` | 与三分量向量 `v` 同向的单位向量，零向量报错 |
| `project(view,point)` | 用显式相机投影世界坐标 `point`，结果与[第 9.6 节](spec_CN.md#96-编译期投影查询)的 `project(view,point)` 格式和裁剪规则相同 |

`project` 不读取或修改当前三维相机，可以单独在二维 SVG 中使用。`view` 是普通对象，接受 `eye`、`target`、`up` 三分量数组和 `near`、`far`、`mode`、`fx`、`fy`、`cx`、`cy`，含义及缺省值见[第 9.2 节](spec_CN.md#92-坐标系外参与内参)。用 `viewBox` 数组或字符串指定视口，省略时使用根画布。画布外须提供 `viewBox` 或完整的 `fx fy cx cy`。仅提供完整内参且没有画布时，裁剪只检查近远面。

```vela
vela! 0.9;
import {project} from "std:3d";

svg! "0 0 240 160" {
  const view={eye:[3,2,7],fx:180,fy:180};
  for(const point of [[0,0,0],[0,1,0],[0,2,0]]) {
    const p=project(view,point);
    if(p && p[5]) {
      circle! $(p[0]) $(p[1]) $(.1*p[2]) fill=#168197;
    }
  }
}
```

## 三维渲染

编译器按当前时刻投影 `d3.scene!` 中的物体。`std:3d` 生成的几何体和手写网格共用相机、光照和消隐规则。需要相互遮挡的物体应放在同一个空间内。导出的 SVG 无需三维运行时。

渲染器按填充分组处理同一网格内的可见面片。相邻面片方向相反的公共边会相互抵消，一条长边与多条短边重合时也能合并。因此，同色共面的两个三角形可以输出为没有接缝的一个轮廓。描边单独处理。用 `contours="silhouette crease"` 隐去平面内部的边，或用 `edges` 显式指定线段。详见[网格消隐和光照](spec_CN.md#94-网格消隐和光照)。

重复实例可共享网格拓扑和变换后的顶点，各自计算材质和可见性。用 `{...view,orbit:45*time}` 表示相机每秒绕目标转 45°。用 `--start` 指定要观察的时刻，导出 MP4 时按帧率计算每帧的视角和遮挡。

```sh
vela export examples/orbit.vela --start 2 --projection-digits 3 -o orbit.svg
vela export examples/orbit.vela -o orbit.mp4
```

`--projection-digits` 控制输出精度，几何和深度计算保留完整精度。短暂遮挡与相机运动的采样方法见[检查三维动画](usage_CN.md#检查三维动画)。
