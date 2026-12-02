using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.EventSystems;
using UnityEngine.UI;

public sealed class CanvasRenderOrderProbe : MonoBehaviour
{
    readonly StringBuilder m_Out = new StringBuilder();
    readonly List<GameObject> m_Objects = new List<GameObject>();
    readonly List<RaycastResult> m_Hits = new List<RaycastResult>();
    Camera m_Cam;
    string m_OutDir;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable("CANVAS_RENDER_ORDER_OUT")))
            return;
        var go = new GameObject("CanvasRenderOrderProbeRunner");
        go.AddComponent<CanvasRenderOrderProbe>();
    }

    IEnumerator Start()
    {
        m_OutDir = Environment.GetEnvironmentVariable("CANVAS_RENDER_ORDER_OUT");
        if (string.IsNullOrEmpty(m_OutDir)) yield break;
        Directory.CreateDirectory(m_OutDir);

        foreach (var c in FindObjectsByType<Camera>(FindObjectsSortMode.None)) DestroyImmediate(c.gameObject);
        foreach (var cv in FindObjectsByType<Canvas>(FindObjectsSortMode.None)) DestroyImmediate(cv.gameObject);

        var camGo = new GameObject("MainCam");
        camGo.transform.position = new Vector3(0f, 0f, -10f);
        m_Cam = camGo.AddComponent<Camera>();
        m_Cam.clearFlags = CameraClearFlags.SolidColor;
        m_Cam.backgroundColor = Color.black;

        var esGo = new GameObject("EventSystem", typeof(EventSystem));
        // Warm up Game view before pixel captures.
        for (int i = 0; i < 5; i++) yield return null;

        // 1. Equal-order runtime overlay roots (OA Red, OB Green, OC Blue)
        {
            var oa = MakeRoot("OA", RenderMode.ScreenSpaceOverlay, 0, Color.red);
            var ob = MakeRoot("OB", RenderMode.ScreenSpaceOverlay, 0, Color.green);
            var oc = MakeRoot("OC", RenderMode.ScreenSpaceOverlay, 0, Color.blue);
            RecOrders("eq.made", oa, ob, oc);
            RecRaycast("eq.made");

            yield return null;
            yield return null;
            RecOrders("eq.settled", oa, ob, oc);
            RecRaycast("eq.settled");
            yield return CapturePixel("eq.settled");

            // Move Z positions: does Z affect overlay renderOrder/raycast/draw?
            oa.transform.position = new Vector3(0f, 0f, -10f);
            ob.transform.position = new Vector3(0f, 0f, 0f);
            oc.transform.position = new Vector3(0f, 0f, 10f);
            yield return null;
            yield return null;
            RecOrders("eq.zMoved", oa, ob, oc);
            RecRaycast("eq.zMoved");
            yield return CapturePixel("eq.zMoved");

            // Reorder root transform siblings
            oa.transform.SetAsLastSibling();
            yield return null;
            yield return null;
            RecOrders("eq.sibling", oa, ob, oc);
            RecRaycast("eq.sibling");
            yield return CapturePixel("eq.sibling");

            // Disable OA, wait, re-enable OA
            oa.enabled = false;
            yield return null;
            yield return null;
            RecOrders("eq.oaDisabled", oa, ob, oc);
            RecRaycast("eq.oaDisabled");
            yield return CapturePixel("eq.oaDisabled");

            oa.enabled = true;
            yield return null;
            yield return null;
            RecOrders("eq.oaReenabled", oa, ob, oc);
            RecRaycast("eq.oaReenabled");
            yield return CapturePixel("eq.oaReenabled");

            ClearScene();
            yield return null;
            yield return null;
        }

        // 2. Different sorting orders + dynamic change
        {
            var oNeg = MakeRoot("ONeg", RenderMode.ScreenSpaceOverlay, -3, Color.red);
            var oZero = MakeRoot("OZero", RenderMode.ScreenSpaceOverlay, 0, Color.green);
            var oPos = MakeRoot("OPos", RenderMode.ScreenSpaceOverlay, 5, Color.blue);
            yield return null;
            yield return null;
            RecOrders("diff.settled", oNeg, oZero, oPos);
            RecRaycast("diff.settled");
            yield return CapturePixel("diff.settled");

            oNeg.sortingOrder = 10;
            yield return null;
            yield return null;
            RecOrders("diff.raised", oNeg, oZero, oPos);
            RecRaycast("diff.raised");
            yield return CapturePixel("diff.raised");

            ClearScene();
            yield return null;
            yield return null;
        }

        // 3. Nested canvases (plain, overrideSorting at 0, +5, -2) + sibling root R1
        {
            var r0 = MakeRoot("R0", RenderMode.ScreenSpaceOverlay, 0, Color.red);
            var nPlain = MakeNested("NPlain", r0.transform, false, 0, Color.yellow, raycaster: false);
            var nOver0 = MakeNested("NOver0", r0.transform, true, 0, Color.green, raycaster: true);
            var nOver5 = MakeNested("NOver5", r0.transform, true, 5, Color.blue, raycaster: true);
            var nOverNeg = MakeNested("NOverNeg", r0.transform, true, -2, Color.cyan, raycaster: true);
            var r1 = MakeRoot("R1", RenderMode.ScreenSpaceOverlay, 0, Color.magenta);
            yield return null;
            yield return null;
            RecOrders("nested.settled", r0, nPlain, nOver0, nOver5, nOverNeg, r1);
            RecRaycast("nested.settled");
            yield return CapturePixel("nested.settled");

            // Drop NOver5 to order 0 -> compare with R0, NOver0, R1
            nOver5.sortingOrder = 0;
            yield return null;
            yield return null;
            RecOrders("nested.drop5", r0, nPlain, nOver0, nOver5, nOverNeg, r1);
            RecRaycast("nested.drop5");
            yield return CapturePixel("nested.drop5");

            ClearScene();
            yield return null;
            yield return null;
        }

        // 4. Overriding canvases under disabled root and disabled nested canvas
        {
            var ra = MakeRoot("RA", RenderMode.ScreenSpaceOverlay, 0, Color.red);
            var rb = MakeRoot("RB", RenderMode.ScreenSpaceOverlay, -3, Color.green);
            var rDisRoot = MakeRoot("RDisRoot", RenderMode.ScreenSpaceOverlay, 0, Color.yellow);
            var oUnderDisRoot = MakeNested("OUnderDisRoot", rDisRoot.transform, true, 0, Color.blue, raycaster: true);
            rDisRoot.enabled = false;

            var rHost = MakeRoot("RHost", RenderMode.ScreenSpaceOverlay, 0, Color.cyan);
            var nDisMid = MakeNested("NDisMid", rHost.transform, false, 0, Color.white, raycaster: false);
            var oUnderDisMid = MakeNested("OUnderDisMid", nDisMid.transform, true, 0, Color.magenta, raycaster: true);
            nDisMid.enabled = false;
            var oUnderDisMidAfter = MakeNested("OUnderDisMidAfter", nDisMid.transform, true, 1, Color.blue, raycaster: true);
            // Trigger a canvas list resort so underDis observes the sorted WorldSpace order.
            oUnderDisRoot.sortingOrder = 1;
            oUnderDisRoot.sortingOrder = 0;

            yield return null;
            yield return null;
            RecOrders("underDis", ra, rb, rDisRoot, oUnderDisRoot, rHost, nDisMid, oUnderDisMid, oUnderDisMidAfter);
            Rec("underDis.meta.OUnderDisRoot", $"{oUnderDisRoot.rootCanvas.name}|{(int)oUnderDisRoot.renderMode}|{oUnderDisRoot.isRootCanvas}");
            Rec("underDis.meta.OUnderDisMid", $"{oUnderDisMid.rootCanvas.name}|{(int)oUnderDisMid.renderMode}|{oUnderDisMid.isRootCanvas}");
            Rec("underDis.meta.OUnderDisMidAfter", $"{oUnderDisMidAfter.rootCanvas.name}|{(int)oUnderDisMidAfter.renderMode}|{oUnderDisMidAfter.isRootCanvas}");
            Rec("underDis.meta.NDisMid", $"{nDisMid.rootCanvas.name}|{(int)nDisMid.renderMode}|{nDisMid.isRootCanvas}");
            RecRaycast("underDis");
            yield return CapturePixel("underDis");

            // Raise OUnderDisRoot above RA: does an overriding canvas under a disabled root draw?
            oUnderDisRoot.sortingOrder = 5;
            yield return null;
            yield return null;
            RecOrders("underDis.raised", ra, rb, rDisRoot, oUnderDisRoot, rHost, nDisMid, oUnderDisMid, oUnderDisMidAfter);
            yield return CapturePixel("underDis.raised");

            ClearScene();
            yield return null;
            yield return null;
        }

        // 5. Sorting layers on Overlay AND ScreenSpaceCamera
        {
            var cBack = MakeRoot("LBack", RenderMode.ScreenSpaceOverlay, 10, Color.red);
            cBack.sortingLayerName = "Back";
            var cDef = MakeRoot("LDef", RenderMode.ScreenSpaceOverlay, 0, Color.green);
            cDef.sortingLayerName = "Default";
            var cFront = MakeRoot("LFront", RenderMode.ScreenSpaceOverlay, -10, Color.blue);
            cFront.sortingLayerName = "Front";
            yield return null;
            yield return null;
            RecOrders("layers", cBack, cDef, cFront);
            Rec("layers.ids", $"{cBack.sortingLayerID},{cDef.sortingLayerID},{cFront.sortingLayerID}");
            RecRaycast("layers");
            yield return CapturePixel("layers");

            ClearScene();
            yield return null;
            yield return null;

            var scBack = MakeRoot("SCBack", RenderMode.ScreenSpaceCamera, -10, Color.red);
            scBack.worldCamera = m_Cam;
            scBack.planeDistance = 5f;
            scBack.sortingLayerName = "Back";
            var scDef = MakeRoot("SCDef", RenderMode.ScreenSpaceCamera, 0, Color.green);
            scDef.worldCamera = m_Cam;
            scDef.planeDistance = 20f;
            scDef.sortingLayerName = "Default";
            var scFront = MakeRoot("SCFront", RenderMode.ScreenSpaceCamera, 10, Color.blue);
            scFront.worldCamera = m_Cam;
            scFront.planeDistance = 10f;
            scFront.sortingLayerName = "Front";
            yield return null;
            yield return null;
            RecOrders("layersCam", scBack, scDef, scFront);
            Rec("layersCam.ids", $"{scBack.sortingLayerID},{scDef.sortingLayerID},{scFront.sortingLayerID}");
            RecRaycast("layersCam");

            // Switching ScreenSpaceCamera -> ScreenSpaceOverlay preserves stored sortingLayerID,
            // while subsequent writes on Overlay are ignored; invalid layer IDs on Camera reset to 0.
            // Also test non-overriding nested canvas under ScreenSpaceCamera and ScreenSpaceCamera with null camera.
            var nCamPlain = MakeNested("NCamPlain", scDef.transform, false, 0, Color.yellow, raycaster: false);
            nCamPlain.sortingLayerName = "Front";
            nCamPlain.overrideSorting = true;
            int idNestedPlainSet = nCamPlain.sortingLayerID;

            var scNullSet = MakeRoot("SCNullSet", RenderMode.ScreenSpaceCamera, 0, Color.cyan);
            scNullSet.sortingLayerName = "Front";
            scNullSet.worldCamera = m_Cam;
            int idNullCamSet = scNullSet.sortingLayerID;

            scFront.renderMode = RenderMode.ScreenSpaceOverlay;
            int idAfterSwitch = scFront.sortingLayerID;
            scFront.sortingLayerName = "Back";
            int idAfterOverlaySet = scFront.sortingLayerID;
            scBack.sortingLayerID = 999999;
            int idAfterInvalidSet = scBack.sortingLayerID;
            Rec("layersCam.setter", $"{idAfterSwitch},{idAfterOverlaySet},{idAfterInvalidSet},{idNestedPlainSet},{idNullCamSet}");

            ClearScene();
            yield return null;
            yield return null;

            // 5a2. ScreenSpaceCamera rotated 180 deg (planeDistance DESC vs world Z DESC) and equal planeDistance differing world Z
            {
                var rotCamGo = new GameObject("RotCam");
                rotCamGo.transform.position = new Vector3(0f, 0f, 10f);
                rotCamGo.transform.rotation = Quaternion.Euler(0f, 180f, 0f);
                var rotCam = rotCamGo.AddComponent<Camera>();
                rotCam.enabled = false;
                var scFar = MakeRoot("SCFar", RenderMode.ScreenSpaceCamera, 0, Color.red);
                scFar.worldCamera = rotCam;
                scFar.planeDistance = 20f;
                var scNear = MakeRoot("SCNear", RenderMode.ScreenSpaceCamera, 0, Color.green);
                scNear.worldCamera = rotCam;
                scNear.planeDistance = 5f;
                yield return null;
                yield return null;
                RecOrders("camRot", scFar, scNear);
                ClearScene();
                DestroyImmediate(rotCamGo);
                yield return null;
                yield return null;

                var camAGo = new GameObject("CamA");
                camAGo.transform.position = new Vector3(0f, 0f, 0f);
                var camA = camAGo.AddComponent<Camera>();
                camA.enabled = false;
                var camBGo = new GameObject("CamB");
                camBGo.transform.position = new Vector3(0f, 0f, 5f);
                var camB = camBGo.AddComponent<Camera>();
                camB.enabled = false;
                var scA = MakeRoot("SCA", RenderMode.ScreenSpaceCamera, 0, Color.red);
                scA.worldCamera = camA;
                scA.planeDistance = 10f;
                var scB = MakeRoot("SCB", RenderMode.ScreenSpaceCamera, 0, Color.green);
                scB.worldCamera = camB;
                scB.planeDistance = 10f;
                yield return null;
                yield return null;
                RecOrders("camTieZ", scA, scB);
                // Move CamA farther in +Z than CamB: camera-space depth is still planeDistance (10), so order stays unchanged.
                camAGo.transform.position = new Vector3(0f, 0f, 15f);
                yield return null;
                yield return null;
                RecOrders("camTieZ.moved", scA, scB);

                // Nested overriding canvases under one ScreenSpaceCamera root: camera-space Z descending breaks equal planeDistance.
                var scNestFar = MakeNested("SCNestFar", scA.transform, true, 0, Color.blue, raycaster: false);
                scNestFar.transform.localPosition = new Vector3(0f, 0f, 50f);
                var scNestNear = MakeNested("SCNestNear", scA.transform, true, 0, Color.yellow, raycaster: false);
                scNestNear.transform.localPosition = new Vector3(0f, 0f, -50f);
                yield return null;
                yield return null;
                RecOrders("camNestZ", scA, scB, scNestFar, scNestNear);

                // Crossed depth: SCB(pd=12) vs SCNestFar under SCA(pd=10, camZ > 12) -> proves root planeDistance is primary.
                scB.planeDistance = 12f;
                yield return null;
                yield return null;
                RecOrders("camCross", scA, scB, scNestFar, scNestNear);

                ClearScene();
                DestroyImmediate(camAGo);
                DestroyImmediate(camBGo);
                yield return null;
                yield return null;

                // Float32 roundtrip control: rotated/offset CamA vs identity CamB at equal planeDistance = 10.
                var camFAGo = new GameObject("CamFA");
                camFAGo.transform.position = new Vector3(0f, 0f, 100f);
                camFAGo.transform.rotation = Quaternion.Euler(0f, 30f, 0f);
                var camFA = camFAGo.AddComponent<Camera>();
                camFA.enabled = false;
                var camFBGo = new GameObject("CamFB");
                camFBGo.transform.position = Vector3.zero;
                var camFB = camFBGo.AddComponent<Camera>();
                camFB.enabled = false;
                var scFA = MakeRoot("SCFA", RenderMode.ScreenSpaceCamera, 0, Color.red);
                scFA.worldCamera = camFA;
                scFA.planeDistance = 10f;
                var scFB = MakeRoot("SCFB", RenderMode.ScreenSpaceCamera, 0, Color.green);
                scFB.worldCamera = camFB;
                scFB.planeDistance = 10f;
                yield return null;
                yield return null;
                RecOrders("camFloatTie", scFA, scFB);
                ClearScene();
                DestroyImmediate(camFAGo);
                DestroyImmediate(camFBGo);
                yield return null;
                yield return null;
            }

            // 5b. WorldSpace renderOrder ignores sortingOrder and orders by InstanceID ascending
            var wa = MakeWorld("WA", Vector3.zero, Color.red);
            wa.sortingOrder = -10;
            var wb = MakeWorld("WB", Vector3.zero, Color.green);
            wb.sortingOrder = 10;
            var wo = MakeRoot("WO", RenderMode.ScreenSpaceOverlay, 0, Color.blue);
            yield return null;
            yield return null;
            RecOrders("worldOrder", wo, wa, wb);

            ClearScene();
            yield return null;
            yield return null;
        }

        // 6. Camera, World, Camera-without-camera, Display 2 (with higher sortingOrder!), Disabled, Inactive
        {
            var o0 = MakeRoot("O0", RenderMode.ScreenSpaceOverlay, 0, Color.red);
            var sc0 = MakeRoot("SC0", RenderMode.ScreenSpaceCamera, 0, Color.green);
            sc0.worldCamera = m_Cam;
            sc0.planeDistance = 5f;
            var sc1 = MakeRoot("SC1", RenderMode.ScreenSpaceCamera, 0, Color.blue);
            sc1.worldCamera = m_Cam;
            sc1.planeDistance = 5f;
            var scNull = MakeRoot("SCNull", RenderMode.ScreenSpaceCamera, 0, Color.yellow);
            var w0 = MakeWorld("W0", new Vector3(0f, 0f, 0f), Color.cyan);
            var w1 = MakeWorld("W1", new Vector3(0f, 0f, 0f), Color.magenta);
            var oDisp2 = MakeRoot("ODisp2", RenderMode.ScreenSpaceOverlay, 5, Color.white);
            oDisp2.targetDisplay = 1;
            var oDis = MakeRoot("ODis", RenderMode.ScreenSpaceOverlay, 0, Color.gray);
            oDis.enabled = false;
            var oInact = MakeRoot("OInact", RenderMode.ScreenSpaceOverlay, 0, Color.gray);
            oInact.gameObject.SetActive(false);

            yield return null;
            yield return null;
            RecOrders("modes", o0, sc0, sc1, scNull, w0, w1, oDisp2, oDis, oInact);
            RecRaycast("modes");

            ClearScene();
            yield return null;
        }

        m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
        File.WriteAllText(Path.Combine(m_OutDir, "values.jsonl"), m_Out.ToString());

        DestroyImmediate(esGo);
        DestroyImmediate(camGo);

#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }

    Canvas MakeRoot(string name, RenderMode mode, int order, Color color)
    {
        var go = new GameObject(name, typeof(RectTransform), typeof(Canvas), typeof(GraphicRaycaster));
        var canvas = go.GetComponent<Canvas>();
        canvas.renderMode = mode;
        canvas.sortingOrder = order;
        AddFullImage(name + "_img", go.transform, color);
        m_Objects.Add(go);
        return canvas;
    }

    Canvas MakeNested(string name, Transform parent, bool overrideSorting, int order, Color color, bool raycaster)
    {
        var go = new GameObject(name, typeof(RectTransform), typeof(Canvas));
        var rt = (RectTransform)go.transform;
        rt.SetParent(parent, false);
        rt.anchorMin = Vector2.zero;
        rt.anchorMax = Vector2.one;
        rt.offsetMin = rt.offsetMax = Vector2.zero;
        var canvas = go.GetComponent<Canvas>();
        canvas.overrideSorting = overrideSorting;
        canvas.sortingOrder = order;
        if (raycaster) go.AddComponent<GraphicRaycaster>();
        AddFullImage(name + "_img", go.transform, color);
        return canvas;
    }

    Canvas MakeWorld(string name, Vector3 pos, Color color)
    {
        var canvas = MakeRoot(name, RenderMode.WorldSpace, 0, color);
        canvas.worldCamera = m_Cam;
        var rt = (RectTransform)canvas.transform;
        rt.position = pos;
        rt.sizeDelta = new Vector2(100f, 100f);
        rt.localScale = Vector3.one * 0.1f;
        return canvas;
    }

    static void AddFullImage(string name, Transform parent, Color color)
    {
        var go = new GameObject(name, typeof(RectTransform));
        var rt = (RectTransform)go.transform;
        rt.SetParent(parent, false);
        rt.anchorMin = Vector2.zero;
        rt.anchorMax = Vector2.one;
        rt.offsetMin = rt.offsetMax = Vector2.zero;
        var img = go.AddComponent<Image>();
        img.color = color;
    }

    void ClearScene()
    {
        foreach (var go in m_Objects)
            if (go != null) DestroyImmediate(go);
        m_Objects.Clear();
    }

    void RecOrders(string prefix, params Canvas[] canvases)
    {
        for (int i = 0; i < canvases.Length; i++)
        {
            var c = canvases[i];
            Rec($"{prefix}.ro.{c.name}", c.renderOrder);
        }
    }

    void RecRaycast(string prefix)
    {
        var data = new PointerEventData(EventSystem.current) { position = new Vector2(Screen.width * 0.5f, Screen.height * 0.5f) };
        m_Hits.Clear();
        EventSystem.current.RaycastAll(data, m_Hits);
        var parts = new List<string>(m_Hits.Count);
        for (int i = 0; i < m_Hits.Count; i++)
        {
            var h = m_Hits[i];
            parts.Add($"{h.module.gameObject.name}/{h.gameObject.name}(sl={h.sortingLayer},so={h.sortingOrder},d={h.depth})");
        }
        Rec($"{prefix}.raycast", string.Join(",", parts));
    }

    IEnumerator CapturePixel(string prefix)
    {
        yield return new WaitForEndOfFrame();
        var tex = ScreenCapture.CaptureScreenshotAsTexture();
        var c = tex.GetPixel(tex.width / 2, tex.height / 2);
        DestroyImmediate(tex);
        int r = c.r > 0.5f ? 1 : 0;
        int g = c.g > 0.5f ? 1 : 0;
        int b = c.b > 0.5f ? 1 : 0;
        string label = (r, g, b) switch
        {
            (1, 0, 0) => "Red",
            (0, 1, 0) => "Green",
            (0, 0, 1) => "Blue",
            (1, 1, 0) => "Yellow",
            (0, 1, 1) => "Cyan",
            (1, 0, 1) => "Magenta",
            (1, 1, 1) => "White",
            _ => "Black",
        };
        Rec($"{prefix}.pixel", label);
    }

    void Rec(string key, int v) =>
        m_Out.Append("{\"k\":\"").Append(key).Append("\",\"v\":").Append(v).Append("}\n");

    void Rec(string key, string v) =>
        m_Out.Append("{\"k\":\"").Append(key).Append("\",\"v\":\"").Append(v.Replace("\\", "\\\\").Replace("\"", "\\\"")).Append("\"}\n");
}
