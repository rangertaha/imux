# The menu

The menu opens on the bar's top line (`$mod+Shift+m`, a click on the
bar's left end, `menu` on the command line, or a right-click on a pane).
It is built when it opens, from the keys bound at that moment and from
what is open, so every item shows the key that runs it. Choosing an item
puts its command and key on the command line, so the menu teaches both.
`/` searches every item at any depth, by its label, its place
(`PANE › Layout`), its command and its key.

Below is the menu of a fresh session with the default config
(`$mod` is Alt): one terminal pane, in TERM mode, on workspace 1.
`›` opens a submenu. An item without a key has no binding and runs from
the menu (or by its command).

```
PANE  WORKSPACES  MODES  KEYS  SESSION  HELP
```

## PANE

The focused pane's items: its modes, what its component adds, then
ctm's commands for any pane.

```
PANE
├── MODES                     ›
│   ├── ● TERM (Default)                      the mode the pane is in
│   └──   TERM › SCROLL       $mod+y
├── ACTIONS                   ›
│   ├── Tab next              gt
│   ├── Tab previous          gT
│   └── Status bar            zS
├── VIEW                      ›
│   ├── Hide from my view     $mod+-
│   └── Panes and views       $mod+Shift+i
├── Rename
├── Split right               $mod+Space h
├── Split down                $mod+Space v
├── Layout                    ›
│   ├── Turn split            $mod+Space e
│   ├── Tabbed                ›
│   │   ├── Top (Default)     $mod+Space w
│   │   ├── Left              $mod+Space Shift+w
│   │   ├── Bottom
│   │   └── Right
│   ├── Stacked               $mod+Space s
│   ├── Cards                 $mod+Space x
│   ├── Carousel              $mod+Space Shift+z
│   └── Default
├── Send to                   ›
│   ├── Workspace 1           $mod+Space Shift+1
│   ├── …
│   └── Workspace 10          $mod+Space Shift+0
├── Lock                      $mod+Shift+x
├── Float                     $mod+Space Shift+Space
├── Fullscreen                $mod+Space f
├── Status bar                zS
└── Close                     $mod+Space Shift+q
```

## WORKSPACES

Each workspace to go to (`●` the one shown), the first free number as
New, then what acts on workspaces.

```
WORKSPACES
├── ● 1                       $mod+Space 1
├── New                       $mod+Space 2
├── Rename
├── Close
├── Save layout               Space l S
├── Load layout               Space l O
├── Map                       $mod+g
├── Explorer                  $mod+\
└── Timer
```

## MODES

Every mode, as the bar's chip names it, with the key that enters it. A
sub-mode is listed under the mode it is entered from. `●` marks the mode
you are in.

```
MODES
├── ● TERM (Default)                          the mode the pane is in
├──   TERM › SCROLL           $mod+y
├──   COMMAND                 $mod+Space
├──   COMMAND › MOVE          $mod+Space m
├──   COMMAND › RESIZE        $mod+Space r
└──   COMMAND › TREE          $mod+Space t
```

## KEYS

Every key bound, by mode and then by task. The keys of one command are
merged on one line (`j, Left`). A mode's keys are shown as you press
them in that mode: COMMAND's without `$mod+Space`, SCROLL's without
`$mod+y`. The pane's own modes come last; SCROLL's keys are dimmed until
the pane is in SCROLL.

```
KEYS
├── COMMAND                              ›
│   ├── Focus                            ›
│   │   ├── Focus left                   j, Left
│   │   ├── Focus down                   k, Down
│   │   ├── Focus up                     l, Up
│   │   ├── Focus right                  ;, Right
│   │   ├── Focus parent                 a
│   │   ├── Focus child                  Shift+a
│   │   ├── Focus back                   o, Ctrl+o
│   │   ├── Focus forward                Shift+o
│   │   └── Focus predicted              Tab
│   ├── Move                             ›
│   │   ├── Move left                    Shift+j, Shift+Left
│   │   ├── Move down                    Shift+k, Shift+Down
│   │   ├── Move up                      Shift+l, Shift+Up
│   │   ├── Move right                   Shift+Right
│   │   ├── Move container to workspace 1    Shift+1
│   │   ├── …
│   │   └── Move container to workspace 10   Shift+0
│   ├── Workspaces                       ›
│   │   ├── Workspace 1                  1
│   │   ├── …
│   │   ├── Workspace 10                 0
│   │   └── Workspace predicted          Shift+Tab
│   ├── Layout                           ›
│   │   ├── Split h                      h, b, |
│   │   ├── Split v                      v, -
│   │   ├── Fullscreen toggle            f, z
│   │   ├── Layout stacking              s
│   │   ├── Layout tabbed                w
│   │   ├── Layout toggle split          e
│   │   ├── Floating toggle              Shift+Space
│   │   ├── Layout tabbed v              Shift+w
│   │   ├── Layout cards                 x
│   │   ├── Layout carousel              Shift+z, `
│   │   └── Collapse                     c
│   ├── Panes                            ›
│   │   ├── Open; mode default           Return
│   │   ├── Kill                         Shift+q
│   │   ├── Undo                         u
│   │   ├── Label                        n
│   │   └── Pane paste                   p
│   ├── Modes                            ›
│   │   ├── Back to TERM                 Escape, i
│   │   ├── RESIZE mode                  r
│   │   ├── MOVE mode                    m
│   │   └── TREE mode                    t
│   ├── Tools                            ›
│   │   ├── Picker launch                d
│   │   ├── Settings                     ,
│   │   ├── Leader                       Space
│   │   ├── Cmdline                      :
│   │   └── Help                         ?
│   ├── Session                          ›
│   │   ├── Host detach                  Shift+e
│   │   └── Host find                    /
│   ├── MOVE mode                        ›
│   │   ├── Enter MOVE                   m
│   │   ├── Focus                        ›
│   │   │   ├── Focus next               Tab
│   │   │   └── Focus prev               Shift+Tab
│   │   ├── Move                         ›
│   │   │   ├── Move left                j, Left
│   │   │   ├── Move down                k, Down
│   │   │   ├── Move up                  l, Up
│   │   │   ├── Move right               ;, Right
│   │   │   ├── Move container to workspace 1    1
│   │   │   ├── …
│   │   │   └── Move container to workspace 10   0
│   │   └── Modes                        ›
│   │       └── Back to TERM             Escape, Return
│   ├── RESIZE mode                      ›
│   │   ├── Enter RESIZE                 r
│   │   ├── Back to TERM                 Escape, Return
│   │   ├── Resize shrink width          j, Left
│   │   ├── Resize grow height           k, Down
│   │   ├── Resize shrink height         l, Up
│   │   ├── Resize grow width            ;, Right
│   │   └── Resize even                  =
│   ├── TREE mode                        ›
│   │   ├── Enter TREE                   t
│   │   ├── Focus                        ›
│   │   │   ├── Focus parent             h, Left
│   │   │   ├── Focus child              l, Right
│   │   │   ├── Focus sibling next       j, Down
│   │   │   ├── Focus sibling prev       k, Up
│   │   │   ├── Focus sibling first      g
│   │   │   ├── Focus sibling last       Shift+g
│   │   │   ├── Focus child 1            1
│   │   │   ├── …
│   │   │   └── Focus child 9            9
│   │   └── Modes                        ›
│   │       └── Back to TERM             Escape, Return
│   └── Leader (Space)                   ›
│       ├── Cmdline                      Space :
│       ├── Help                         Space ?
│       ├── Menu                         Space M
│       ├── Menu workspace               Space W
│       ├── Find                         ›
│       │   ├── Picker commands          Space f c
│       │   ├── Picker launch            Space f f
│       │   └── Picker open              Space f o
│       ├── Map                          Space g
│       ├── Layout                       ›
│       │   ├── Host layouts             Space l O
│       │   ├── Cmdline layout save      Space l S
│       │   ├── Split h                  Space l b
│       │   ├── Layout cards             Space l c
│       │   ├── Layout toggle split      Space l e
│       │   ├── Layout stacking          Space l s
│       │   ├── Layout tabbed v          Space l t
│       │   ├── Split v                  Space l v
│       │   ├── Layout tabbed            Space l w
│       │   └── Layout carousel          Space l z
│       ├── Mode                         ›
│       │   ├── MOVE mode                Space m m
│       │   └── RESIZE mode              Space m r
│       ├── Exit                         Space q
│       ├── Stats                        Space s
│       └── Picker launch                Space Space
├── TERM ($mod)                          ›
│   ├── Layout                           ›
│   │   ├── Split h; open                $mod+h
│   │   ├── Split v; open                $mod+v
│   │   └── Expand                       $mod+Shift+c
│   ├── Panes                            ›
│   │   ├── Lock                         $mod+Shift+x
│   │   ├── Pane-cmdline                 :                (dimmed)
│   │   ├── Pane scroll                  $mod+y, $mod+PageUp
│   │   ├── Pane search                  $mod+/
│   │   └── Pane buffers                 $mod+Shift+p
│   ├── Modes                            ›
│   │   └── COMMAND mode                 $mod+Space, $mod+;
│   ├── Tools                            ›
│   │   ├── Explore                      $mod+\
│   │   ├── Map                          $mod+g
│   │   ├── Cmdline                      $mod+:
│   │   ├── Leader                       Space            (dimmed)
│   │   ├── Help                         $mod+?
│   │   └── Menu                         $mod+Shift+m
│   └── Session                          ›
│       ├── Host detach                  $mod+Shift+d
│       ├── Host sessions                $mod+Shift+s
│       ├── Host panes                   $mod+Shift+i
│       ├── Host panes bring             $mod+Shift+b
│       ├── Host hide                    $mod+-
│       └── Host find                    $mod+Shift+f
└── TERM (sh)                            ›
    ├── Tab next                         gt
    ├── Tab previous                     gT
    ├── Status bar                       zS
    └── SCROLL mode                      ›
        ├── Enter SCROLL                 $mod+y
        ├── Up                           k, Up
        ├── Down                         j, Down
        ├── Left                         h, Left
        ├── Right                        l, Right
        ├── Word                         w
        ├── Word back                    b
        ├── Word end                     e
        ├── Line start                   0, Home
        ├── Line first                   ^
        ├── Line end                     $, End
        ├── View top                     H
        ├── View middle                  M
        ├── View bottom                  L
        ├── Scroll up                    Ctrl+y
        ├── Scroll down                  Ctrl+e
        ├── Half page up                 Ctrl+u
        ├── Half page down               Ctrl+d
        ├── Page up                      Ctrl+b, PageUp
        ├── Page down                    Ctrl+f, PageDown
        ├── Top                          gg
        ├── Bottom                       G
        ├── Search                       /
        ├── Search back                  ?
        ├── Next                         n
        ├── Previous                     N
        ├── Select                       v, Space
        ├── Select lines                 V
        ├── Swap                         o
        ├── Copy                         y, Return
        ├── Copy line                    Y
        ├── Paste                        p
        ├── Edit                         E
        ├── Exit                         q, i
        └── Escape                       Escape
```

In a terminal pane, the plain keys bound in TERM (`:`, `Space`, `?`) are
typed into the program, so TERM ($mod) shows them dimmed, or leaves them
out where a `$mod` key runs the same command (Help). They run their
commands in panes that take neither every key nor typing.

`TERM (sh)` is named after the pane's program, so it reads differently
for another program (`TERM (nvim)`).

## SESSION

The host's own items.

```
SESSION
├── Detach                    $mod+Shift+d
└── Kill session
```

## HELP

For someone who knows none of the keys yet.

```
HELP
├── Learn: a five-minute tour
├── Keys and commands         ?
├── Search commands           Space f c
├── Command line              $mod+:
├── COMMAND mode              $mod+Space
├── The leader's keys         Space
└── Find in this menu         /
```

`Space l S`, `Space f c` and the other `Space` keys are the leader's,
written as the menu draws them: from a terminal pane the leader is
`$mod+Space` (COMMAND) then `Space`.
