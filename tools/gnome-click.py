#!/usr/bin/env python3
# Clicks on a GNOME of its own, for tools/gnome-shot.sh.
import dbus,time,sys
b=dbus.SessionBus(); r=dbus.Interface(b.get_object('org.gnome.Mutter.RemoteDesktop','/org/gnome/Mutter/RemoteDesktop'),'org.gnome.Mutter.RemoteDesktop')
s=dbus.Interface(b.get_object('org.gnome.Mutter.RemoteDesktop',r.CreateSession()),'org.gnome.Mutter.RemoteDesktop.Session'); s.Start(); time.sleep(.5)
def ev(c): return str(dbus.Interface(b.get_object('org.gnome.Shell','/org/gnome/Shell'),'org.gnome.Shell').Eval(c)[1])
def go(x,y):
    for _ in range(3000):
        px,py=map(int,ev('global.get_pointer().slice(0,2).toString()').strip('"').split(','))
        if (px,py)==(x,y): break
        s.NotifyPointerMotionRelative(float(max(-20,min(20,x-px))),float(max(-20,min(20,y-py)))); time.sleep(.01)
    time.sleep(.3)
def press(c): s.NotifyPointerButton(c,True); time.sleep(.08); s.NotifyPointerButton(c,False); time.sleep(1)
go(100,300); press(273)
if sys.argv[1]!='menu': go(*map(int,sys.argv[1:3])); press(272)
time.sleep(1)
print('POINTER',ev('global.get_pointer().toString()'))
print('KINDS',ev('imports.gi.St.Clipboard.get_default().get_mimetypes(imports.gi.St.ClipboardType.CLIPBOARD).toString()'))
ev('imports.gi.St.Clipboard.get_default().get_content(imports.gi.St.ClipboardType.CLIPBOARD,"text/uri-list",(c,b)=>{global.got=new TextDecoder().decode(b.get_data())})'); time.sleep(1); print('GOT',ev('global.got'))
