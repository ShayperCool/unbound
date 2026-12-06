# NavMesh path-cost, raycast-area and agent-placement probe

Level and query scenarios on NavMeshes built at run time (`NavMeshBuilder` from box sources: a floor,
cost areas level with it and holes cut into it), recorded identically in the Unity Editor and in
Unbound by `PathProbe` (`Assets/Scripts`). Parts sit off the 1/6 m voxel grid so that the builders
agree on the mesh (`meshN.vertices` is logged for every level to show it).

| scenario | what it records |
| --- | --- |
| `cost.pool`, `cost.offset`, `cost.strips`, `cost.mixed` | `NavMesh.CalculatePath` corners over pools, strips and holes at several area costs, ends and places (which way round a cost area the route goes, and where it crosses) |
| `hole.symmetric`, `hole.shapes` | routes round holes moved a little off the line between the ends, a wall with a gap, two boxes, a turned box, an L, a pocket |
| `carve.sides`, `carve.mud` | the same round carved `NavMeshObstacle` boxes, with the carved tile's polygons (`polyX.pN`: vertices in order, sorted) |
| `ray.area` | `NavMesh.Raycast` over water and mud strips, a wall and rays from far off the NavMesh, with area masks excluding the areas |
| `snap.enable`, `snap.warp`, `snap.destination`, `snap.reach`, `snap.reachtype` | where the agent's transform is right after `AddComponent`, activation, `enabled`, `Instantiate`, `Warp` and `SetDestination`, in the update and LateUpdate of the next frames, and how far from the NavMesh an agent is still placed |
| `link.snap` | links over a 2 m gap whose ends lie either side of the agent radius (0.5 m, and 2 m for a second agent type) across and either side of the climb above: which connect (paths over them or round by another link) |
| `link.wide` | 4 m wide links: paths straight across at several lateral offsets (also beyond the width), one whose start lies partly off the NavMesh; agents crossing them one at a time (nextOffMeshLinkData, currentOffMeshLinkData, where they end) |
| `link.wideoff` | a 4 m wide link whose ends lie 0.2 m off the NavMesh across the gap: a wide end does not attach (no snap across it) |
| `link.widetile` | a 4 m wide link whose ends cross the tile edge at z = 0: paths and an agent across it on both sides of the edge |
| `carve.shortcut` | 5.33 m tiles; an agent going round a wall's end while a carved gap opens in tiles its path does not cross: whether it turns back to take the gap (Unity: no) |
| `replan.vis`, `replan.topo`, `replan.topofar`, `replan.budget` | agents without avoidance given a path (SetPath) searched without an area, the long way round: across a water strip (cost 1) when it costs the agent 1, 10, or its mask excludes it; back through mud closing a wall's end, one agent per update in Unity's slot order, one given the path again after 0.4 s, on a floor cut into many polygons, with pathfindingIterationsPerFrame 1 while another agent waits for a long path (where, how many corners, remainingDistance, pathPending each frame) |
| `replan.none` | NavMeshObstacle capsules (not carving) on the line of an agent without avoidance and of one with avoidance; an agent with avoidance and one without started 0.3 m apart |
| `link.repath` | three agents on partial paths over inactive links that open at frame 30: autoRepath on near the gap, autoRepath off, autoRepath on far away (status and isPathStale every frame) |
| `place.moved` | a NavMesh of 4 x 4 tiles of 5.33 m added where it was built, moved off the tile grid, moved and turned 30 and 90 degrees: SamplePosition over a grid of points, rays and paths across tiles and round two walls, an agent walking across tiles, each in the NavMesh's own frame |
| `place.links` | a 9 m link and a 2 m wide link from a NavMesh of 5.33 m tiles to a copy of it 5 m away, moved, or moved and turned 30 degrees: paths both ways, SamplePosition at the end, an agent crossing |
| `place.adjacent` | one floor built as two NavMeshes whose bounds meet at a tile edge: whether paths, rays and an agent cross from one to the other, and where each ends past its bounds |
| `sync.updatePosition` | `updatePosition` turned off while the transform (in Update or LateUpdate), `nextPosition` or a walking agent moves, then on again (and a move right after); transforms moved by script with it on, in Update and LateUpdate: the transform and `nextPosition` right after, in LateUpdate and in the next frames |
| `funnel.reversed` (`--profile reversed-portal`) | paths crossing a wide link onto a second floor and turning back through a narrow ground-to-ground portal strictly inside the open funnel cone (discriminating offset-only swap from no swap and full swap), an unreversed straight control, reverse crossings, and pure-ground U-turns round a thin central wall |

    python3 tests/projects/navpath/run.py editor  --label L              # two Editor captures
    python3 tests/projects/navpath/run.py publish --label L              # both equal: the reference
    UNBOUND=<binary> python3 tests/projects/navpath/run.py unbound       # Unbound against it

`--scenario PREFIX` runs only the scenarios starting with it (`editor` and `unbound`).

Measured (Unity 6000.0.71f1, `Reference/unity-6000.0.71f1.json`):

- Paths follow the cheapest way as the search weighs it: each polygon's node sits at the portal point
  nearest the node it was reached from (placed once), a way costs the distance times the area cost
  of the polygon it crosses, the estimate is the distance from the end to the polygon. Pools cross
  or go round at the costs where the two ways tie in that weight, not in the straight-line length.
- A straight path through a mesh vertex exactly has no corner there: the funnel makes a corner only where a
  portal lies strictly beyond a side, with offsets from the apex within 1e-4 counted as zero.
- A ray stopped at an edge by the area mask reports the refused polygon's area; stopped by a wall, none;
  a start far from the NavMesh is no hit (infinite position and distance).
- `AddComponent` on an active object puts the transform on the NavMesh at once. Activation, `enabled`
  and `Warp` keep the transform (a warp: the given position) until the next frame's AI update
  (neither the same frame's update nor its LateUpdate); `nextPosition` is on the NavMesh at once.
  Agents are placed up to 20 radii sideways and 15 radii in height from the NavMesh (the agent's own radius: measured with 0.5, 1 and 2; not its height or agent type).
  `baseOffset` set moves the transform.
- `updatePosition` turned on again moves the transform to `nextPosition` at the next frame's AI update, not in
  the setter; a transform moved while it was off (in Update or LateUpdate) does not move the agent, one moved
  after turning it on does; turning it off takes in a script move made before. A transform moved by script
  with `updatePosition` on, in Update or LateUpdate, goes onto the NavMesh at the next frame's AI update.

- A carved hole is cut per group of connected polygons of a tile: the group's hole is the convex hull
  of what the hole covers of it; each polygon is cut by the hull's edges into triangles (each edge
  inside the polygon with the polygon's corner farthest outside it, fans from the hull's corners over
  the corners between), merged in order into convex pieces of at most six vertices (`polyX.*`), and the
  routes round the hole follow those pieces.

- A link's end attaches within the agent type's radius across and its climb in height. A wide link's
  ends are segments attached only to the polygons they cross (no snap): paths cross it straight at
  their offset, held to the part of each end over the NavMesh; an agent's next link is reported from
  where its path reaches the link.
- A NavMesh added at a position and rotation answers queries on all its tiles as where it was built (in
  its own frame), and links land on it wherever their starts are; NavMeshes built and added separately do not connect where their edges meet; a
  runtime build ends within one voxel past its bounds.
- A NavMesh change does not replan a path: a stale partial path is searched again (autoRepath) once
  its end is the agent's next corner within its radius; with autoRepath off it stays partial and stale.
- Walking agents shorten their path: at every update a straight shortcut (the ray from the agent to
  its second corner, taken when that costs at least 1 and less than the way through the first
  corner; to its only corner when it has one) replaces the corridor's start with the polygons the
  ray crosses, up to the last the corridor holds; and once per update, the agent of all of them that
  has waited longest (more than 0.5 s walking with more than two corridor polygons; the first in
  slot order of equals; the wait goes on through a new path) has its corridor searched again for 8
  iterations, used only if the search ends within them, outside pathfindingIterationsPerFrame (at 1
  the same agents turn at the same frames). remainingDistance follows the corners from where the
  agent stands after its step. Agents without avoidance gather no neighbours: they are never pushed
  apart and walk through NavMeshObstacles; an agent with avoidance overlapping one is pushed out
  alone.

Listed, not gated (`run.py` header): `two.p1`, a line grazing a vertex: the builders place that vertex
about 2e-6 apart, on either side of the line; `carve.rules` `poly.p47`/`poly.p51` (polygon fan merge tie
from tile starting vertex). `link.wide` (167/167) and `place.links` (163/163) now match completely and
are gated.

Q376's runtime raster-bounds correction resolves both initial `replan.topofar` corner-count
failures: `a.given` and `mask.given` are now 7 in both engines. All 1687 values match the
unchanged Unity 6000.0.71f1 reference. The existing comparator and its listed-key policy
are unchanged; the keys no longer produce differences.

### Obstacle separation and contact

A non-carving obstacle affects avoidance along a route. The probe records the route status
while the agent steers past the obstruction, and records a position change when an agent starts
inside a capsule. The control with Quality None moves through the same capsule.
[Unity 6.0 NavMeshObstacle](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AI.NavMeshObstacle.html)
[AI Navigation 2.0 Manual](https://docs.unity3d.com/Packages/com.unity.ai.navigation@2.0/manual/AboutObstacles.html)

In Unity 6000.0.71f1, a stationary agent contributes separation steering before collision
prediction. A capsule with the same radius contributes to collision prediction and contact.
The steering change first occurs at frame 91 in `replan.none`, when the participant enters
the separation range. All 578 values now match the original reference.

An upright capsule enters the neighbor list using its center and horizontal bounds. The chosen
neighbor contributes its widest horizontal section across the agent's height, both for velocity
sampling and contact. A capsule shorter than its diameter has a spherical section. With both radii
at 0.5 m, the shaft pushes the agent to 1.0 m from the capsule axis. A cap 0.25 m beyond the agent's
height pushes it to 0.933 m, and a capsule fully above the agent leaves its position unchanged.
On the capsule axis the contact moves the agent along positive X, including when its destination
lies along negative Z. Shaft contact uses the direction of any nonzero offset from the axis.
When only a cap reaches the agent's height, contact resolves away from the nearest point on
the cap section's circumference. The scaled capsule control records the first three steps
while an agent starts inside that section. Seam and apex controls cover the exact endpoints
and neighboring floating-point heights. Projection uses the original capsule center to retain
those distinctions.

The dedicated profile records 759 values and prints every difference. Boolean records keep
their type in the comparison. It includes six steering
controls and varies capsule height, scale, agent speed, and starting positions inside and outside
the cap section.
The main and stacked-link profiles continue to use their original references.

    UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/navpath/run.py editor --profile obstacle-separation --label L
    UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/navpath/run.py publish --profile obstacle-separation --label L
    UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 UNBOUND=<binary> python3 tests/projects/navpath/run.py unbound --profile obstacle-separation --label L


### Obstacle shapes

The `obstacle-shapes` profile (scenario `steer.shapes`, reference
`Reference/unity-6000.0.71f1/obstacle-shapes.json`, two identical Linux Editor captures per
round, each round keeping the earlier values) places an agent at six points inside and near a
non-carving obstacle (`contact.<shape>.s<i>`: its position in the first three frames) and walks
one past it on two lanes (`steer.<shape>.z<lane>`: position and velocity every fifth frame).
Boxes: `box` (1 x 2 x 1, spanning the agent's height exactly), `boxlong`, `boxturn` (turned 30
degrees about the vertical), `boxscaled`, `boxbig`, tilted ones (`boxtilt`, `boxtilt1`,
`boxtilt10`, `boxtilt001`, `boxtiltx`), at other heights (`boxsunk`, `boxfloor`, `boxraised`,
`boxinside*`, `boxhead`, `boxfeet`, `boxtall`, `boxabove`), turned as an FBX root (`boxfbx*`);
capsules `caplying`, `captilt` (45 degrees about z) and `captiltx` (45 degrees about x); and a
box crossing the lane (`steer.boxmoving*`, carving only while still or not carving, at the
floor and sunk 0.1 m).

In Unity 6000.0.71f1 boxes are avoided, and push agents out, by their outline: every box that
overlaps the agent's height, also one carving only while still as it moves. The exceptions
are a box above the agent (`boxabove`) and boxes spanning the agent's height exactly (`box`,
`boxlong`, `boxturn`, `boxscaled`, `boxbig`, `steer.boxmoving`), their bottom a float step above
the agent's feet and their top at its head: agents walk through those because box clipping keeps
corners and edge intersections strictly inside `(0, agent.height)`. The same box 0.1 m lower, or
turned as an FBX root, is avoided. Unbound reproduces box clipping, 2D convex-hull contact (including
clamped-endpoint X-axis contact direction and reciprocal contact normalization), and padded moving
segments in velocity sampling for both boxes and capsules; all 7290 of 7290 values in
`obstacle-shapes` are gated and matching.

A lying or tilted capsule clips its shaft against the agent's height span with the horizontal cap
margin `(1 - |axis.y|) * radius`, keeping full radius while the shaft overlaps the agent's height
and clipped cap radius `sqrt(r^2 - dy^2)` when the entire shaft lies above or below it (collapsing
to a single inward-pushing cap circle only when `|axis.y| > 0.99`, bracketed by `cap8low` at 8
degrees vs `cap85low` at 8.5 degrees and `capspheretilt` for zero-shaft tilted capsules, and keeping
the unclipped far endpoint when it still lies within `radius` of the agent's height as measured by
`cap45shortlow`, `cap45shortlow2`, `cap45shorthigh` and `cap45low`), and ranks as a neighbour by
the half-diagonal of its horizontal extents without a vertical pre-cull (`caprank`, `caprankyaw`,
`caprankoverhead`). Walking past a lying or tilted capsule adds its clipped endpoints as circles
and its shaft as a padded moving segment to velocity sampling. Unbound matches every capsule value
and all 7290 of 7290 total values in `obstacle-shapes`.

    UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/navpath/run.py editor --profile obstacle-shapes --label L
    UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/navpath/run.py publish --profile obstacle-shapes --label L
    UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 UNBOUND=<binary> python3 tests/projects/navpath/run.py unbound --profile obstacle-shapes --label L

### Reversed ground portals

The `reversed-portal` profile (scenario `funnel.reversed`, reference
`Reference/unity-6000.0.71f1/reversed-portal.json`, two byte-identical Linux GPU Editor captures,
224 values, every value gated) records paths that cross reversed ground-to-ground portals seen from
the funnel apex:

- Two floors connected by a 4 m wide `NavMeshLinkData` where the path enters the second floor and
  turns back (`-Z`) through a narrow ground-to-ground portal strictly inside the open funnel cone
  (`wide.south_right`, `wide.south_left`, `wide.mid_right`, `wide.mid_left`), discriminating
  Unity's offset-only portal swap from both no-swap and full offset+point swap, alongside
  `wide.off_start`, an unreversed straight control (`wide.straight_ctrl`), and reverse crossings
  (`wide.back_right`, `wide.back_left`).
- Pure-ground U-turns round a thin central wall with a cost strip across the turn (`uturn.right`,
  `uturn.left`, `uturn.tight`).

All 224 values match Unity 6000.0.71f1.

    UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/navpath/run.py editor --profile reversed-portal --label L
    UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/navpath/run.py publish --profile reversed-portal --label L
    UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 UNBOUND=<binary> python3 tests/projects/navpath/run.py unbound --profile reversed-portal --label L

The `layers` diagnostic profile records stacked data separately from the main regression
reference. Run it with an explicit release and keep its failing output for the follow-up:

    UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/navpath/run.py editor --profile layers --label L
    UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/navpath/run.py publish --profile layers --label L
    UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 UNBOUND=<binary> python3 tests/projects/navpath/run.py unbound --profile layers --label L --details 100000

Its canonical reference is `Reference/unity-6000.0.71f1/layers.json`. Two independent
GPU Editor captures agree byte for byte. All 30 scenarios and 5826 values are compared
with the existing tolerance. Every missing, extra or differing value fails this profile;
there are no listed-key exceptions. The default gate continues to run the main profile.
The current engine differs in 523 values across 18 scenarios; 12 scenarios match.
The comparison reports every missing and extra corner coordinate as well as differing
values. This diagnostic currently fails and does not establish multilayer support.

| diagnostic group | differing values |
| --- | ---: |
| Two/four/eight-layer point links, one/three copies | 406 |
| Eight-layer wide links, one/three copies | 28 |
| Remove, restore and recreate lifetime controls | 49 |
| Source-bake climb controls | 18 |
| Add a closer floor to a valid upper connection | 22 |


`LayerProbe` varies one, two, four and eight overlapping floor pairs, point and 4 m wide
links, and one or three coincident links per layer. It records every source/target layer
pair, the path status and every corner. One-layer controls match. With point links, the
Editor connects only the chosen source and landing layer, while Unbound can connect
several stacked layers. With eight layers, wide links retain complete reachability but
some corner heights differ. These results distinguish connection ownership from route
selection; they do not establish a universal fixed connection budget.

Lifetime controls remove the selected lower floor, restore it, then recreate the link.
The Editor's lower route becomes partial on removal, remains partial after restoration,
and completes after the link is recreated. An existing upper connection stays on the
upper floor after a closer lower floor is added. Rebuilding all connections at each
world refresh would contradict those controls. The implementation follow-up needs
persistent point-end ownership and selective reconnection before changing capacity.
Additional controls vary the source bake's climb between 0.1 and 1.2 m while holding
the registered agent type fixed. An endpoint 0.25 m above the floor connects and one
1 m above it does not, for both bakes. Wider ranges, carving, data updates and other
releases remain unmeasured.

The [Unity 6000.0 AddLink API](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AI.NavMesh.AddLink.html)
documents link creation and validity, not a stacked-layer selection or rebinding order.
The [CalculatePath API](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AI.NavMesh.CalculatePath.html)
returns true for complete and partial paths. The diagnostic records both the Boolean
and status so partial paths cannot be counted as successful crossings.

Q385 leaves the original query scope unchanged: 23 `place.links` values and two
`link.wide` approach offsets. Landing polygon selection alone does not resolve these
routes, and a blanket portal reset at a link has no measured general rule. The height
agent scope also stays at 14/816 in navbaked. Imported height sampling still matches
103/103; runtime height generation is a separate unsupported feature, with its warning
retained. Source triangles alone would not supply a reduced walkable height surface
and its per-tile query structure. No funnel, arrival or height correction is fitted to
these fixtures.

Q426 rechecks the query and height scope after the link-activation correction.
Bent routes remain at 23 differing values, wide-link approaches at two, and post
avoidance at 17. Straight-path endpoint projection alone does not reduce any of
these counts. No shared funnel or approach rule was established; the bent landing
routes and agent approaches remain separate cases.

The separate stacked-link replay still fails strictly in 523 of 5826 values,
across 18 of 30 scenarios. Point-end ownership and connection lifetime remain
open; the removal, restoration, recreation and added-closer-floor controls still
exclude a global reconnect as a general correction. Wide eight-layer corner
heights remain distinct from reachability. Runtime height generation needs its
own walkable height surface, reduction and per-tile query data, including the
documented terrain-orientation and preserveTilesOutsideBounds controls. These
items remain queue work, rather than being approximated by raw source triangles
or an arbitrary layer limit. References, listed keys and tolerances are unchanged.


Q462 reruns the main profile after the placement-state and braking corrections: routes
remain 23/163, wide-link approaches 2/167 and post avoidance 17/578. The full
comparison report is unchanged. The optional navmesh corridor diagnostic isolates
one live-agent history difference; it does not establish a shared rule for these
placed-route and approach cases. No new funnel reset, sample weight or arrival
threshold is selected from them.

The separate stacked-link profile still fails in 523/5826 values across 18/30
scenarios. Its ownership and lifetime controls still rule out reconnecting every
point link on every refresh. A fixed layer capacity does not explain the point
bindings or the eight-layer wide-link corner heights. Persistent ownership and
selective reconnection remain a separate implementation task.

Q519 binds each end of a point link to the NavMesh data whose polygon is nearest it, within the
agent type's climb, and keeps that binding while the data stays (rebinding as described in the gap
row `Stacked runtime link ownership and lifetime`). The layers profile falls from 523/5826 values
in 18/30 scenarios to 28 in 2: the eight-layer wide links' corner heights. The main profile's bent
routes (23), wide-link offsets (2) and post avoidance (17) are unchanged.
