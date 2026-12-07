using UnityEngine.Playables;
public class CustomPlayableSo : PlayableAsset { public override Playable CreatePlayable(PlayableGraph graph, UnityEngine.GameObject owner) => Playable.Null; }
