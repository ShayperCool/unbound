# eventtypefilter

Measures `UnityEngine.Event.type`, `Event.GetTypeForControl`, `Event.isMouse`,
`Event.isKey`, `Event.isScrollWheel`, `Event.ToString`, `Event.Equals`, and the
`Event(Event)` copy constructor across all 25 `EventType` values in five IMGUI clip
contexts (`inside.root` inside `OnGUI`, `inside.inGroup` inside a containing
`GUI.BeginGroup`, `inside.clippedOut` inside an off-cursor `GUI.BeginGroup`,
`inside.clippedOut.kb5` with `GUIUtility.keyboardControl = 5`, and `between` in
`Update` after `OnGUI`), with `GUI.enabled` true/false and `GUIUtility.hotControl`
`0`, `5`, and `7`, against Unity 6000.0.71f1.
