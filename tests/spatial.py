"""Ordinary VELA record constructors shared by the renderer fixtures."""

LIB = '''import * as spatial from "std:3d";
import {pcm} from "std:audio";
function text3(x,y,z,text="",**attrs){ ({kind:"text",x,y,z,text,...attrs}) }
function stage(children,**view){ spatial.scene(view,children) }
function group3(children,**attrs){ spatial.group(attrs,children) }
function point3(x,y,z,**attrs){ spatial.point({x,y,z},attrs) }
function line3(x1,y1,z1,x2,y2,z2,**attrs){ spatial.line({x1,y1,z1,x2,y2,z2},attrs) }
function rect3(x,y,z,width,height,**attrs){ ({kind:"rect",x,y,z,width,height,...attrs}) }
function circle3(cx,cy,cz,r,**attrs){ ({kind:"circle",cx,cy,cz,r,...attrs}) }
function ellipse3(cx,cy,cz,rx,ry,**attrs){ ({kind:"ellipse",cx,cy,cz,rx,ry,...attrs}) }
function polygon3(points,**attrs){ spatial.polygon({points},attrs) }
function polyline3(points,**attrs){ ({kind:"polyline",points,...attrs}) }
function mesh3(vertices,faces,**attrs){ spatial.mesh({vertices,faces},attrs) }
function plane3(x,y,z,width,height,**attrs){ spatial.plane({x,y,z,width,height},attrs) }
'''


def render_source(body, view="", setup="", canvas="0 0 100 100"):
    return ('vela! 0.9;'+LIB+'svg! "' + canvas + '" {' + setup +
            'stage! ' + view + ' {' + body + '}}')
