using UnityEditor;
using UnityEngine;

[assembly: Localization("ProbeGroup")]

public static class LocalizedProbeCaller
{
    static object[] Val(GUIContent c) => c == null
        ? null
        : new object[] { c.text, c.tooltip, c.image != null, c.image != null ? c.image.name : null };

    public static object[] Record()
    {
        var tNullTip1 = L10n.TextContent("LocNullTip");
        var tNullTip2 = L10n.TextContent("LocNullTip");
        var tWithTip1 = L10n.TextContent("LocWithTip", "LocTip");
        var tWithTip2 = L10n.TextContent("LocWithTip", "LocTip");
        var wiPipe1 = L10n.TextContentWithIcon("LocLabel|LocTip", "Transform Icon");
        var wiPipe2 = L10n.TextContentWithIcon("LocLabel|LocTip", "Transform Icon");
        var icNullTip1 = L10n.IconContent("Transform Icon");
        var icNullTip2 = L10n.IconContent("Transform Icon");
        var tempArr = L10n.TempContent(new[] { "LX" }, new[] { "LTX" });
        return new object[]
        {
            Val(tNullTip1), ReferenceEquals(tNullTip1, tNullTip2),
            Val(tWithTip1), ReferenceEquals(tWithTip1, tWithTip2),
            Val(wiPipe1), ReferenceEquals(wiPipe1, wiPipe2),
            Val(icNullTip1), ReferenceEquals(icNullTip1, icNullTip2),
            Val(tempArr[0]),
        };
    }
}
