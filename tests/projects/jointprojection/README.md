# jointprojection

Joint projection and the configurable joint's frame options, measured in the Unity 6000.0.71f1
Editor (`Assets/Scripts/JointProjectionProbe.cs`; two byte-identical Linux batch Editor captures
in `Reference/unity-6000.0.71f1/`). Every fifth physics step for 2 s (0.02 s steps), each body's
position and rotation:

* `configurable/*`, `character/*`: a kinematic anchor and four links 1 m apart along +x, the
  last 200 times as heavy, each jointed to the one before at its near end, swinging down from the
  horizontal. ConfigurableJoints (a hinge about z: angular x free, the rest locked) with
  `projectionMode` None, PositionAndRotation at the defaults (0.1 m, 180 degrees) and tight
  (0.01 m, 5 degrees); CharacterJoints with `enableProjection` off, on at the defaults and tight.
  Without projection the heavy link pulls its joint apart (5.98 m between the last two links at
  2 s in the Editor); with it the chain holds (1.09 m, and 1.00 m tight).
* `configurable/distanceonly`, `configurable/angleonly`: the configurable chain projected by
  distance alone (0.01 m, 180 degrees) and by angle alone (1000 m, 1 degree).
* `frame/*`: a ConfigurableJoint on a body turned 90 degrees about y, free to slide 0.3 m along
  its x axis, pushed along world x and z: with `configuredInWorldSpace` the axis and secondary
  axis are world directions (`frame/world` slides along world x, `frame/worldaxis`, axis along z,
  along world z; `frame/worldturnedanchor`, the connected body turned instead, along world x),
  without it the body's own (`frame/local*`); drives toward a target position (`frame/*drive`)
  and rotation (`frame/*rotdrive`) act in that frame. `frame/pair` and `frame/pairswapped`: a
  joint between two dynamic bodies with a drive and a limit, and the same with `swapBodies`:
  swapped, the solver takes the connected body as the joint's first body, which moves the pair
  visibly otherwise (about 0.05 in rotation from step 5). A swapped joint to the world is
  unmeasured (Unbound does not swap it).

Unbound passes projection to PhysX's own (the joint's projection flag, the distance and the
angle in radians as its linear and angular tolerances), builds a world-space joint's frame from
the axes as world directions, and for `swapBodies` makes the connected body the native joint's
first actor (frames and mass scales with it). Tolerance 1e-3. The strained chains are chaotic:
the Editor's own chains change by 1e-16 to 1e-9 from the first steps when other bodies are added
to the scene, and Unbound's differ from the Editor's by about 1e-9 in the rotations from the
first step, growing past the tolerance late in the run (`residuals.json`, 59 values); every
frame scenario matches.

Not measured: `currentForce`/`currentTorque` of a swapped joint, the obsolete
`JointProjectionMode.PositionOnly` (reported, not projected), projection on HingeJoint and
FixedJoint (no such API).

    python3 tests/projects/jointprojection/run.py record --label L     # twice, then publish
    python3 tests/projects/jointprojection/run.py publish L1 L2
    UNBOUND=<binary> python3 tests/projects/jointprojection/run.py gate

### Articulation trees

The articulation profiles measure Unity 6000.0.71f1 on Linux. The tree
profile covers fixed, prismatic, revolute and spherical links, a plain
Transform between links, degree indices, gravity, and a falling tree
that lands on a floor. The axis profile separates locked axes and checks
gravity with zero, default and increased damping. Values compare at
absolute tolerance 1e-4. Record with articulations.py record and select
articulation-tree or articulation-axes with --profile.

The `articulation-ownership` profile activates a parent body and child collider, clones
the pair, and moves the clone across default and local physics scenes in both directions.
It checks hit and collision ownership, contact placement on the body, trigger phases,
a fixed tree's total degrees of freedom, and a scaled anchor after re-enabling matching.

The `articulation-settings` profile covers disabled and re-enabled ancestors, reparenting,
movable-base degrees of freedom, solver iteration settings shared across a tree, live
changes during a fall and angular damping after a rigidbody impact.

The `articulation-runtime` profile pins and releases a moving base, checks explicit scaled
anchors before and after a live edit, and observes collider owners while enabled or disabled.
It records the nonconvex mesh case and checks the physical effects of mass, joint friction and
solver iterations during motion. The ownership profile also checks signed collision velocities
and body IDs delivered by both public contact events.

The `articulation-controls` profile measures an anchor edit while inactive followed by
activation and damping, live `matchAnchors` re-enabling on displaced prismatic and revolute
links, public `Physics.ContactEvent` exit reporting when a touching articulation link is
disabled, and the exact nonconvex `MeshCollider` error diagnostics under an `ArticulationBody`
and after re-enabling under a dynamic `Rigidbody`.

The `articulation-drives` profile (58 values from two byte-identical Linux Unity 6000.0.71f1
batch Editor captures) measures default `xDrive`/`yDrive`/`zDrive` (`forceLimit = float.MaxValue`)
and `maxJointVelocity` (`0` on root and inactive children, `100` on active children), non-finite
property rejection (with exact struct vs `SetDrive*` error text and silent `SetDriveLimits` NaN
rejection), `lowerLimit <= upperLimit` clamping, absolute `1e-6` delta suppression across all six
`SetDrive*` mutators (bracketed at `5e-7`, `2e-6`, and magnitude `100`), live `maxJointVelocity` read-after-write and negative-value
persistence across steps and sibling additions, revolute limits stopping a gravity swing, Force drives
(uncapped vs low `forceLimit`, requiring `eDRIVE_LIMITS_ARE_FORCES`), mass-independent Acceleration
drives, Target and Velocity drives with live `SetDrive*` updates, `maxJointVelocity` clamping on
Force drives, prismatic X/Y/Z drives and velocity direction, 3-DOF spherical drives/limits,
multi-link per-link `jointPosition`/`jointVelocity`/`jointAcceleration`/`jointForce` read/write
isolation, and `ArticulationReducedSpace` bounds exceptions.

The `articulation-dynamics` profile (155 values from two byte-identical Linux Unity 6000.0.71f1
batch Editor captures) measures default `linearVelocity`/`angularVelocity`/`velocity`/`maxLinearVelocity`
(`100`)/`maxAngularVelocity` (`50`)/`maxDepenetrationVelocity` (`10`)/`sleepThreshold` (`0.005`) and
`IsSleeping()` (`false`), inactive body zero-returns and dropped writes on re-enable, live velocity
read/write/clamping, non-root child velocity writes and sleeping zero-velocity wake, negative/NaN/Infinity
limit writes, active-disable-reenable reset, sibling-rebuild persistence, live `Physics.sleepThreshold`/
`defaultMaxDepenetrationVelocity`/`defaultMaxAngularSpeed` defaults, non-finite velocity/force/torque/position
error diagnostics, `AddForce`/`AddRelativeForce`/`AddTorque`/`AddRelativeTorque` across all four `ForceMode`s
plus invalid `ForceMode` fallback (including zero-vector order and `immovable` root/child controls),
`GetAccumulatedForce`/`GetAccumulatedTorque` (including `step == 0` error, post-step clearing, and live
`mass`-change cancellation), `AddForceAtPosition` (Force/Impulse torque generation and Acceleration/VelocityChange
rejection), `GetPointVelocity`/`GetRelativePointVelocity` on 90-degree rotated and non-uniformly scaled links,
`TeleportRoot` (deferred transform sync, wake-on-teleport, immovable root teleport, non-root error, and
non-finite no-error diagnostic), tree-wide `Sleep`/`IsSleeping`/`WakeUp`/zero-force no-wake/sleep-clears-forces/
shared `sleepThreshold` natural-sleep controls, and `maxDepenetrationVelocity` overlap-separation speed clamping.

The `articulation-mass` profile (102 values from two byte-identical Linux Unity 6000.0.71f1
batch Editor captures) measures default `automaticCenterOfMass` (`true`), `automaticInertiaTensor`
(`true`), `centerOfMass`, `worldCenterOfMass`, `inertiaTensor`, and `inertiaTensorRotation` on
colliderless, trigger-only, offset box, and scaled links; inactive zero/identity reads (including
`worldInertiaTensorMatrix`) and serialized write persistence across enable; partial overrides
(`centerOfMass` recomputing automatic inertia via parallel-axis theorem, `inertiaTensor` preserving
automatic CoM and restoring stored `m_InertiaRotation` only when `automaticCenterOfMass` is true,
`inertiaTensorRotation` flipping `automaticInertiaTensor` and applying stored `m_InertiaTensor`,
`mass` rescaling automatic vs preserving explicit inertia, `ResetCenterOfMass`, `ResetInertiaTensor`
from a diverged `inertiaTensorRotation`, `automatic*` toggles in both orders including full reverse
toggle-off, and collider resize recomputing automatic vs preserving explicit mass); dynamics controls
(custom CoM torque lever arm, rotated principal inertia axes, and rotated `worldInertiaTensorMatrix`);
validation diagnostics (`Inertia tensor must be greater than zero in all coordinates.`, `Inertia tensor
rotation components must be finite.`, `+Infinity` inertia tensor pass-through to zero readback,
unnormalized/zero quaternion, non-finite CoM); sibling-rebuild persistence; and `Object.Instantiate`
cloning.

The `articulation-batch` profile (111 values from two byte-identical Linux Unity 6000.0.71f1
batch Editor captures) measures `GetJointPositions`/`SetJointPositions`, `GetJointVelocities`/
`SetJointVelocities`, `GetJointAccelerations`/`SetJointAccelerations`, `GetJointForces`/`SetJointForces`,
`GetDriveTargets`/`SetDriveTargets`, `GetDriveTargetVelocities`/`SetDriveTargetVelocities`,
`driveForce`, and `GetDriveForces` across immovable-root (9-DOF tree with Revolute, X-axis Prismatic,
1-DOF/2-DOF/3-DOF Spherical, and Fixed links) and movable-root (8-entry cache with 6 leading zeros
plus Revolute and Y-axis Prismatic links) hierarchies: 2-unlocked-axis Spherical `dofCount == 3`,
pre-filled list overwrite on cache reads vs immovable-root append on drive-target reads, non-root
read/write access, radian/degree conversion on angular drives, Force/Acceleration/Target/Velocity
drive forces and `forceLimit` clamping, cache-size mismatch error diagnostics, `null` list handling,
non-finite drive-target rejection per link, inactive-body zero returns, and 0-DOF/6-DOF single-body
trees.

The `articulation-invdyn` profile (91 values from two byte-identical Linux Unity 6000.0.71f1 batch Editor
captures) measures `ArticulationJacobian`, `GetDenseJacobian`, `GetJointGravityForces` (including
mid-frame `Physics.gravity` mutation before `Simulate`), `GetJointCoriolisCentrifugalForces`,
`GetJointExternalForces` (including `step == 0f` with and without pending forces),
`GetJointForcesForAcceleration` (pre- and post-`Physics.Simulate`), `GetClosestPoint`,
`PublishTransform`, and `SnapAnchorToClosestContact` across immovable-root
branching trees (Revolute, Prismatic, 2-unlocked-axis Spherical), movable-root trees, single-body
trees, inactive bodies, null list arguments, DOF-mismatch diagnostics, diverged-transform
`PublishTransform` restoration, compound/trigger/no-collider `GetClosestPoint`, and parent-chain
`SnapAnchorToClosestContact` (both `matchAnchors = false` and `matchAnchors = true` parent-anchor
update control, root no-op, and skipping disabled intermediate articulation bodies).

The `articulation-layers-ccd` profile (35 values from two byte-identical Linux Unity 6000.0.71f1
batch Editor captures) measures `ArticulationBody.includeLayers`, `excludeLayers`, and
`collisionDetectionMode`: defaults, inactive reads/writes, `Instantiate` cloning, static-wall
and articulation-vs-articulation `excludeLayers`/`includeLayers` filtering (with `excludeLayers`
taking precedence over `includeLayers`), compound child-collider inheritance, combined
`Collider`/`ArticulationBody` masks, `Collider.layerOverridePriority` tie-breaking, live refilter
after clearing `excludeLayers`, trigger overlaps, and `Discrete`/`Continuous`/`ContinuousDynamic`/
`ContinuousSpeculative` CCD (including live switching from `Discrete` to `Continuous`, dynamic
`Discrete` wall penetration vs `ContinuousDynamic`/`ContinuousSpeculative` stopping, and
prismatic child-link CCD).

The `articulation-nonconvex` profile (32 values from two byte-identical Linux Unity 6000.0.71f1
batch Editor captures) measures nonconvex `MeshCollider` (`convex = false`) and `TerrainCollider`
behavior on `ArticulationBody` and `Rigidbody` hierarchies: rejection on movable and immovable
roots, child links, and child `GameObject`s (no raycast/dynamic hit, `attachedArticulationBody == null`,
`attachedRigidbody == null`, `GeometryType.Invalid`, empty bounds, exact diagnostic text logged once
per mesh and re-logged on `sharedMesh` swap), `convex` toggling with automatic `centerOfMass`
updates, `isTrigger`/`convex` error guards, same-`GameObject` `TerrainCollider` + `ArticulationBody`/
`Rigidbody` component conflict diagnostics, tree-collider rejection on child `TerrainCollider`s, and
ancestor disable/re-enable vs shapeless-reparent lifecycle transitions.

The `articulation-topology` profile (66 values from two byte-identical Linux Unity 6000.0.71f1 batch
Editor captures) measures live joint-type and axis-lock edits (`FixedJoint -> RevoluteJoint ->
PrismaticJoint` X/Y/Z + `LimitedMotion -> SphericalJoint` 3/2/1 DOFs `-> FixedJoint`, sleeping tree
wake-up, and all-axes-locked fallback on Revolute/Prismatic/Spherical joints), live hierarchy
reparenting (`SetParent` detaching a subtree to a movable root, attaching a root/subtree to another
stepped tree preserving link order, velocity, and built parent anchors, same-tree reparenting with
`matchAnchors = true` vs `false` controls, and cross-tree reparenting), and runtime `AddComponent`,
`enabled` toggling, `SetActive`, `DestroyImmediate`, and deferred `Destroy` across `index`, `isRoot`,
`dofCount`, `GetDofStartIndices`, `GetJointPositions`, `GetDenseJacobian`, and `GetJointGravityForces`.
