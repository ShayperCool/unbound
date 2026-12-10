using System;
using UnityEngine;

namespace UnityEditor
{
    [Serializable]
    internal partial class ZoomableArea
    {
        public enum YDirection
        {
            Positive = 0,
            Negative = 1,
        }

        const float DefaultMinScale = 1e-5f;
        const float DefaultMaxScale = 100000f;
        const float DefaultMinWidth = 0.05f;
        const float DefaultSliderSize = 13f;

        [SerializeField] bool m_HRangeLocked;
        [SerializeField] bool m_VRangeLocked;
        public bool hZoomLockedByDefault;
        public bool vZoomLockedByDefault;

        [SerializeField] float m_HBaseRangeMin = 0f;
        [SerializeField] float m_HBaseRangeMax = 1f;
        [SerializeField] float m_VBaseRangeMin = 0f;
        [SerializeField] float m_VBaseRangeMax = 1f;

        [SerializeField] bool m_HAllowExceedBaseRangeMin = true;
        [SerializeField] bool m_HAllowExceedBaseRangeMax = true;
        [SerializeField] bool m_VAllowExceedBaseRangeMin = true;
        [SerializeField] bool m_VAllowExceedBaseRangeMax = true;

        float m_HScaleMin = DefaultMinScale;
        float m_HScaleMax = DefaultMaxScale;
        float m_VScaleMin = DefaultMinScale;
        float m_VScaleMax = DefaultMaxScale;
        float m_MinWidth = DefaultMinWidth;

        [SerializeField] bool m_ScaleWithWindow;
        [SerializeField] bool m_HSlider = true;
        [SerializeField] bool m_VSlider = true;
        [SerializeField] bool m_IgnoreScrollWheelUntilClicked;
        [SerializeField] bool m_EnableMouseInput = true;
        [SerializeField] bool m_EnableSliderZoomHorizontal = true;
        [SerializeField] bool m_EnableSliderZoomVertical = true;

        public bool m_UniformScale;
        [SerializeField] YDirection m_UpDirection = YDirection.Positive;
        [SerializeField] Rect m_DrawArea = new Rect(0f, 0f, 100f, 100f);
        [SerializeField] internal Vector2 m_Scale = new Vector2(1f, -1f);
        [SerializeField] internal Vector2 m_Translation = new Vector2(0f, 0f);
        [SerializeField] float m_MarginLeft;
        [SerializeField] float m_MarginRight;
        [SerializeField] float m_MarginTop;
        [SerializeField] float m_MarginBottom;
        [SerializeField] Rect m_LastShownAreaInsideMargins = new Rect(0f, 0f, 100f, 100f);
        internal int areaControlID;
        [SerializeField] bool m_MinimalGUI;

        public ZoomableArea()
        {
            m_MinimalGUI = false;
        }

        public ZoomableArea(bool minimalGUI)
        {
            // Matches Unity 6000.0.71f1 Editor: the 1-argument constructor leaves m_MinimalGUI false
            // while the 2- and 3-argument constructors apply minimalGUI and slider zoom flags.
            m_MinimalGUI = false;
        }

        public ZoomableArea(bool minimalGUI, bool enableSliderZoom)
            : this(minimalGUI, enableSliderZoom, enableSliderZoom)
        {
        }

        public ZoomableArea(bool minimalGUI, bool enableSliderZoomHorizontal, bool enableSliderZoomVertical)
        {
            m_MinimalGUI = minimalGUI;
            m_EnableSliderZoomHorizontal = enableSliderZoomHorizontal;
            m_EnableSliderZoomVertical = enableSliderZoomVertical;
        }

        public bool hRangeLocked { get => m_HRangeLocked; set => m_HRangeLocked = value; }
        public bool vRangeLocked { get => m_VRangeLocked; set => m_VRangeLocked = value; }
        public float hBaseRangeMin { get => m_HBaseRangeMin; set => m_HBaseRangeMin = value; }
        public float hBaseRangeMax { get => m_HBaseRangeMax; set => m_HBaseRangeMax = value; }
        public float vBaseRangeMin { get => m_VBaseRangeMin; set => m_VBaseRangeMin = value; }
        public float vBaseRangeMax { get => m_VBaseRangeMax; set => m_VBaseRangeMax = value; }
        public bool hAllowExceedBaseRangeMin { get => m_HAllowExceedBaseRangeMin; set => m_HAllowExceedBaseRangeMin = value; }
        public bool hAllowExceedBaseRangeMax { get => m_HAllowExceedBaseRangeMax; set => m_HAllowExceedBaseRangeMax = value; }
        public bool vAllowExceedBaseRangeMin { get => m_VAllowExceedBaseRangeMin; set => m_VAllowExceedBaseRangeMin = value; }
        public bool vAllowExceedBaseRangeMax { get => m_VAllowExceedBaseRangeMax; set => m_VAllowExceedBaseRangeMax = value; }

        public float hRangeMin
        {
            get => m_HAllowExceedBaseRangeMin ? float.NegativeInfinity : m_HBaseRangeMin;
            set => SetRangeBound(ref m_HBaseRangeMin, ref m_HAllowExceedBaseRangeMin, value);
        }

        public float hRangeMax
        {
            get => m_HAllowExceedBaseRangeMax ? float.PositiveInfinity : m_HBaseRangeMax;
            set => SetRangeBound(ref m_HBaseRangeMax, ref m_HAllowExceedBaseRangeMax, value);
        }

        public float vRangeMin
        {
            get => m_VAllowExceedBaseRangeMin ? float.NegativeInfinity : m_VBaseRangeMin;
            set => SetRangeBound(ref m_VBaseRangeMin, ref m_VAllowExceedBaseRangeMin, value);
        }

        public float vRangeMax
        {
            get => m_VAllowExceedBaseRangeMax ? float.PositiveInfinity : m_VBaseRangeMax;
            set => SetRangeBound(ref m_VBaseRangeMax, ref m_VAllowExceedBaseRangeMax, value);
        }

        static void SetRangeBound(ref float baseBound, ref bool allowExceed, float value)
        {
            if (float.IsInfinity(value))
            {
                allowExceed = true;
            }
            else
            {
                allowExceed = false;
                baseBound = value;
            }
        }

        public float minWidth
        {
            get => m_MinWidth;
            set => m_MinWidth = value > 0f ? value : DefaultMinWidth;
        }

        public float hScaleMin
        {
            get => m_HScaleMin;
            set => m_HScaleMin = Mathf.Clamp(value, DefaultMinScale, DefaultMaxScale);
        }

        public float hScaleMax
        {
            get => m_HScaleMax;
            set => m_HScaleMax = Mathf.Clamp(value, DefaultMinScale, DefaultMaxScale);
        }

        public float vScaleMin
        {
            get => m_VScaleMin;
            set => m_VScaleMin = Mathf.Clamp(value, DefaultMinScale, DefaultMaxScale);
        }

        public float vScaleMax
        {
            get => m_VScaleMax;
            set => m_VScaleMax = Mathf.Clamp(value, DefaultMinScale, DefaultMaxScale);
        }

        public bool scaleWithWindow { get => m_ScaleWithWindow; set => m_ScaleWithWindow = value; }

        public bool hSlider
        {
            get => m_HSlider;
            set
            {
                Rect current = rect;
                m_HSlider = value;
                rect = current;
            }
        }

        public bool vSlider
        {
            get => m_VSlider;
            set
            {
                Rect current = rect;
                m_VSlider = value;
                rect = current;
            }
        }

        public bool ignoreScrollWheelUntilClicked { get => m_IgnoreScrollWheelUntilClicked; set => m_IgnoreScrollWheelUntilClicked = value; }
        public bool enableMouseInput { get => m_EnableMouseInput; set => m_EnableMouseInput = value; }
        protected bool allowSliderZoomHorizontal => m_EnableSliderZoomHorizontal;
        protected bool allowSliderZoomVertical => m_EnableSliderZoomVertical;
        public bool uniformScale { get => m_UniformScale; set => m_UniformScale = value; }

        public YDirection upDirection
        {
            get => m_UpDirection;
            set
            {
                if (m_UpDirection != value)
                {
                    m_UpDirection = value;
                    m_Scale.y = -m_Scale.y;
                }
            }
        }

        public Vector2 scale => m_Scale;
        public Vector2 translation => m_Translation;

        public float margin
        {
            set => m_MarginLeft = m_MarginRight = m_MarginTop = m_MarginBottom = value;
        }

        public float leftmargin { get => m_MarginLeft; set => m_MarginLeft = value; }
        public float rightmargin { get => m_MarginRight; set => m_MarginRight = value; }
        public float topmargin { get => m_MarginTop; set => m_MarginTop = value; }
        public float bottommargin { get => m_MarginBottom; set => m_MarginBottom = value; }

        public float vSliderWidth => !m_VSlider || m_MinimalGUI ? 0f : DefaultSliderSize;
        public float hSliderHeight => !m_HSlider || m_MinimalGUI ? 0f : DefaultSliderSize;

        public Rect drawRect => m_DrawArea;

        internal void SetDrawRectHack(Rect r)
        {
            m_DrawArea = r;
        }

        public Rect rect
        {
            get => new Rect(m_DrawArea.x, m_DrawArea.y, m_DrawArea.width + vSliderWidth, m_DrawArea.height + hSliderHeight);
            set
            {
                Rect newDrawArea = new Rect(value.x, value.y, value.width - vSliderWidth, value.height - hSliderHeight);
                if (newDrawArea != m_DrawArea)
                {
                    if (m_ScaleWithWindow)
                    {
                        m_DrawArea = newDrawArea;
                        shownAreaInsideMargins = m_LastShownAreaInsideMargins;
                    }
                    else
                    {
                        m_Translation += new Vector2(
                            (newDrawArea.width - m_DrawArea.width) * 0.5f,
                            (newDrawArea.height - m_DrawArea.height) * 0.5f);
                        m_DrawArea = newDrawArea;
                    }
                }
                EnforceScaleAndRange();
            }
        }

        public Rect shownArea
        {
            get
            {
                if (m_UpDirection == YDirection.Positive)
                {
                    return new Rect(
                        -m_Translation.x / m_Scale.x,
                        -(m_Translation.y - m_DrawArea.height) / m_Scale.y,
                        m_DrawArea.width / m_Scale.x,
                        m_DrawArea.height / -m_Scale.y);
                }
                return new Rect(
                    -m_Translation.x / m_Scale.x,
                    -m_Translation.y / m_Scale.y,
                    m_DrawArea.width / m_Scale.x,
                    m_DrawArea.height / m_Scale.y);
            }
            set
            {
                float clampedWidth = value.width == 0f ? 0.0001f : value.width;
                float clampedHeight = value.height == 0f ? 0.0001f : value.height;
                if (m_UpDirection == YDirection.Positive)
                {
                    m_Scale.x = m_DrawArea.width / clampedWidth;
                    m_Scale.y = -m_DrawArea.height / clampedHeight;
                    m_Translation.x = -value.x * m_Scale.x;
                    m_Translation.y = m_DrawArea.height - value.y * m_Scale.y;
                }
                else
                {
                    m_Scale.x = m_DrawArea.width / clampedWidth;
                    m_Scale.y = m_DrawArea.height / clampedHeight;
                    m_Translation.x = -value.x * m_Scale.x;
                    m_Translation.y = -value.y * m_Scale.y;
                }
                EnforceScaleAndRange();
            }
        }

        public Rect shownAreaInsideMargins
        {
            get
            {
                float left = m_MarginLeft / m_Scale.x;
                float right = m_MarginRight / m_Scale.x;
                float absScaleY = Mathf.Abs(m_Scale.y);
                float top = m_MarginTop / absScaleY;
                float bottom = m_MarginBottom / absScaleY;

                Rect area = shownArea;
                area.x += left;
                area.width -= left + right;
                if (m_UpDirection == YDirection.Positive)
                    area.y += bottom;
                else
                    area.y += top;
                area.height -= top + bottom;
                return area;
            }
            set
            {
                float drawWidth = m_DrawArea.width - m_MarginLeft - m_MarginRight;
                float drawHeight = m_DrawArea.height - m_MarginTop - m_MarginBottom;
                if (drawWidth <= 0f || drawHeight <= 0f)
                {
                    shownArea = value;
                    return;
                }
                float clampedWidth = value.width == 0f ? 0.0001f : value.width;
                float clampedHeight = value.height == 0f ? 0.0001f : value.height;
                m_Scale.x = drawWidth / clampedWidth;
                m_Translation.x = m_MarginLeft - value.x * m_Scale.x;
                if (m_UpDirection == YDirection.Positive)
                {
                    m_Scale.y = -drawHeight / clampedHeight;
                    m_Translation.y = m_DrawArea.height - m_MarginBottom - value.y * m_Scale.y;
                }
                else
                {
                    m_Scale.y = drawHeight / clampedHeight;
                    m_Translation.y = m_MarginTop - value.y * m_Scale.y;
                }
                EnforceScaleAndRange();
            }
        }

        public void SetTransform(Vector2 newTranslation, Vector2 newScale)
        {
            m_Scale = newScale;
            m_Translation = newTranslation;
            EnforceScaleAndRange();
        }

        public void EnforceScaleAndRange()
        {
            float minH = Mathf.Max(m_HScaleMin, DefaultMinScale);
            float maxH = Mathf.Max(m_HScaleMax, minH);
            float minV = Mathf.Max(m_VScaleMin, DefaultMinScale);
            float maxV = Mathf.Max(m_VScaleMax, minV);

            if (!float.IsNaN(m_Scale.x))
                m_Scale.x = Mathf.Clamp(m_Scale.x, minH, maxH);

            if (!float.IsNaN(m_Scale.y))
            {
                if (m_UpDirection == YDirection.Positive)
                    m_Scale.y = Mathf.Clamp(m_Scale.y, -maxV, -minV);
                else
                    m_Scale.y = Mathf.Clamp(m_Scale.y, minV, maxV);
            }

            Rect area = shownAreaInsideMargins;
            bool adjusted = false;
            if (!m_HAllowExceedBaseRangeMin && area.xMin < m_HBaseRangeMin)
            {
                area.x = m_HBaseRangeMin;
                adjusted = true;
            }
            if (!m_HAllowExceedBaseRangeMax && area.xMax > m_HBaseRangeMax)
            {
                float maxWidth = m_HAllowExceedBaseRangeMin ? area.width : Mathf.Min(area.width, m_HBaseRangeMax - m_HBaseRangeMin);
                area.width = maxWidth;
                area.x = m_HBaseRangeMax - maxWidth;
                adjusted = true;
            }
            if (!m_VAllowExceedBaseRangeMin && area.yMin < m_VBaseRangeMin)
            {
                area.y = m_VBaseRangeMin;
                adjusted = true;
            }
            if (!m_VAllowExceedBaseRangeMax && area.yMax > m_VBaseRangeMax)
            {
                float maxHeight = m_VAllowExceedBaseRangeMin ? area.height : Mathf.Min(area.height, m_VBaseRangeMax - m_VBaseRangeMin);
                area.height = maxHeight;
                area.y = m_VBaseRangeMax - maxHeight;
                adjusted = true;
            }

            if (adjusted)
            {
                float drawWidth = m_DrawArea.width - m_MarginLeft - m_MarginRight;
                float drawHeight = m_DrawArea.height - m_MarginTop - m_MarginBottom;
                if (drawWidth > 0f && area.width > 0f)
                {
                    m_Scale.x = Mathf.Clamp(drawWidth / area.width, minH, maxH);
                    m_Translation.x = m_MarginLeft - area.x * m_Scale.x;
                }
                if (drawHeight > 0f && area.height > 0f)
                {
                    float absY = Mathf.Clamp(drawHeight / area.height, minV, maxV);
                    if (m_UpDirection == YDirection.Positive)
                    {
                        m_Scale.y = -absY;
                        m_Translation.y = m_DrawArea.height - m_MarginBottom - area.y * m_Scale.y;
                    }
                    else
                    {
                        m_Scale.y = absY;
                        m_Translation.y = m_MarginTop - area.y * m_Scale.y;
                    }
                }
            }

            m_LastShownAreaInsideMargins = shownAreaInsideMargins;
        }
    }
}
