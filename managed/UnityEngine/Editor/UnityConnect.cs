using System;
using System.Runtime.InteropServices;
using UnityEngine.UIElements;

namespace UnityEditor.Connect
{
    internal enum COPPACompliance
    {
        COPPAUndefined = 0,
        COPPACompliant = 1,
        COPPANotCompliant = 2,
    }

    internal enum CloudConfigUrl
    {
        CloudCore = 0,
        CloudCollab = 1,
        CloudWebauth = 2,
        CloudLogin = 3,
        CloudLicense = 4,
        CloudActivation = 5,
        CloudIdentity = 6,
        CloudPortal = 7,
        CloudPerfEvents = 8,
        CloudAdsDashboard = 9,
        CloudServicesDashboard = 10,
        CloudPackagesApi = 11,
        CloudPackagesKey = 12,
        CloudAssetStoreUrl = 13,
    }

    internal partial struct ConnectInfo
    {
        internal bool m_Initialized;
        internal bool m_Ready;
        internal bool m_Online;
        internal bool m_LoggedIn;
        internal bool m_WorkOffline;
        internal bool m_ShowLoginWindow;
        internal bool m_Error;
        internal string m_LastErrorMsg;
        internal bool m_Maintenance;

        public bool initialized => m_Initialized;
        public bool ready => m_Ready;
        public bool online => m_Online;
        public bool loggedIn => m_LoggedIn;
        public bool workOffline => m_WorkOffline;
        public bool showLoginWindow => m_ShowLoginWindow;
        public bool error => m_Error;
        public string lastErrorMsg => m_LastErrorMsg ?? "";
        public bool maintenance => m_Maintenance;
    }

    internal partial struct ProjectInfo
    {
        internal bool m_Valid;
        internal bool m_BuildAllowed;
        internal bool m_ProjectBound;
        internal string m_ProjectId;
        internal string m_ProjectGUID;
        internal string m_ProjectName;
        internal string m_OrganizationId;
        internal string m_OrganizationName;
        internal string m_OrganizationForeignKey;
        internal CoppaCompliance m_COPPA;
        internal bool m_CoppaLock;
        internal bool m_MoveLock;

        public bool valid => m_Valid;
        public bool buildAllowed => m_BuildAllowed;
        public bool projectBound => m_ProjectBound;
        public string projectId => m_ProjectId ?? "";
        public string projectGUID => m_ProjectGUID ?? "";
        public string projectName => m_ProjectName ?? "";
        public string organizationId => m_OrganizationId ?? "";
        public string organizationName => m_OrganizationName ?? "";
        public string organizationForeignKey => m_OrganizationForeignKey ?? "";
        public CoppaCompliance COPPA => m_COPPA;
        public bool coppaLock => m_CoppaLock;
        public bool moveLock => m_MoveLock;
    }

    [Serializable]
    [StructLayout(LayoutKind.Sequential)]
    internal partial class UserInfo
    {
        internal bool m_Valid;
        internal string m_UserId = "anonymous";
        internal string m_UserName = "anonymous";
        internal string m_DisplayName = "anonymous";
        internal string m_PrimaryOrg = "";
        internal bool m_Whitelisted;
        internal string m_OrganizationForeignKeys = "";
        internal string m_AccessToken = "";
        internal string[] m_OrganizationNames = Array.Empty<string>();

        public UserInfo() { }

        public bool valid => m_Valid;
        public string userId => m_UserId ?? "";
        public string userName => m_UserName ?? "";
        public string displayName => m_DisplayName ?? "";
        public string primaryOrg => m_PrimaryOrg ?? "";
        public bool whitelisted => m_Whitelisted;
        public string organizationForeignKeys => m_OrganizationForeignKeys ?? "";
        public string accessToken => m_AccessToken ?? "";
        public string[] organizationNames => m_OrganizationNames ?? Array.Empty<string>();
    }

    internal delegate void StateChangedDelegate(ConnectInfo state);
    internal delegate void ProjectRefreshedDelegate(ProjectInfo state);
    internal delegate void ProjectStateChangedDelegate(ProjectInfo state);
    internal delegate void UserStateChangedDelegate(UserInfo state);

    /// <summary>
    /// Unbound's offline/unauthenticated Unity Connect state matching the unauthenticated
    /// Unity 6000.0.71f1 Editor (measured: tests/projects/xrservices, uc.*).
    /// </summary>
    [InitializeOnLoad]
    [Unbound.EditorFaithful("measured: tests/projects/xrservices (uc.*: unauthenticated Editor state)")]
    internal partial class UnityConnect
    {
        static readonly UnityConnect s_Instance = new UnityConnect();
        readonly UserInfo m_UserInfo = new UserInfo();
        ProjectInfo m_ProjectInfo;
        ConnectInfo m_ConnectInfo = new ConnectInfo
        {
            m_Initialized = true,
            m_Ready = true,
            m_Online = false,
            m_LoggedIn = false,
            m_WorkOffline = false,
            m_ShowLoginWindow = false,
            m_Error = false,
            m_LastErrorMsg = "",
            m_Maintenance = false,
        };

        UnityConnect() { }

        public static UnityConnect instance => s_Instance;
        public static bool preferencesEnabled => false;
        public static bool skipMissingUPID => false;

        public bool online => m_ConnectInfo.online;
        public bool loggedIn => m_ConnectInfo.loggedIn;
        public bool projectValid => m_ProjectInfo.valid;
        public bool workingOffline => m_ConnectInfo.workOffline;
        public string configuration => "production";
        public bool isDisableServicesWindow => false;
        public bool isDisableUserLogin => false;
        public string lastErrorMessage => "Unknown Unity Connect error (0). Please contact support at support@unity.com";
        public int lastErrorCode => 0;
        public UserInfo userInfo => m_UserInfo;
        public bool isUserInfoReady => false;
        public ProjectInfo projectInfo => m_ProjectInfo;
        public ConnectInfo connectInfo => m_ConnectInfo;
        public bool canBuildWithUPID => true;

        public ProjectInfo GetProjectInfo() => m_ProjectInfo;
        public UserInfo GetUserInfo() => m_UserInfo;
        public ConnectInfo GetConnectInfo() => m_ConnectInfo;
        public string GetEnvironment() => "production";
        public string GetAPIVersion() => "0.2";
        public string GetUserId() => m_UserInfo.userId;
        public string GetUserName() => m_UserInfo.userName;
        public string GetUserDisplayName() => m_UserInfo.displayName;
        public string GetAccessToken() => m_UserInfo.accessToken;
        public string GetProjectGUID() => m_ProjectInfo.projectGUID;
        public string GetProjectName() => m_ProjectInfo.projectName;
        public string GetOrganizationId() => m_ProjectInfo.organizationId;
        public string GetOrganizationName() => m_ProjectInfo.organizationName;
        public string GetOrganizationForeignKey() => m_ProjectInfo.organizationForeignKey;

#pragma warning disable CS0067
        public event StateChangedDelegate StateChanged;
        public event ProjectRefreshedDelegate ProjectRefreshed;
        public event ProjectStateChangedDelegate ProjectStateChanged;
        public event UserStateChangedDelegate UserStateChanged;
#pragma warning restore CS0067
    }

    public partial interface IProjectEditorDrawer
    {
        VisualElement GetVisualElement();
        event Action stateChangeButtonFired;
    }

    /// <summary>
    /// Project settings COPPA compliance drawer UI wrapper (measured: tests/projects/xrservices, drawer.coppa).
    /// </summary>
    [Unbound.EditorFaithful("measured: tests/projects/xrservices (drawer.coppa)")]
    public partial class CoppaDrawer : IProjectEditorDrawer, IDisposable
    {
        readonly VisualElement m_Root;
        bool m_Disposed;

        public CoppaDrawer()
        {
            m_Root = new VisualElement();
            m_Root.Add(new TemplateContainer());
        }

        public VisualElement GetVisualElement() => m_Root;

        public void Dispose()
        {
            if (m_Disposed) return;
            m_Disposed = true;
            stateChangeButtonFired = null;
            exceptionCallback = null;
        }

#pragma warning disable CS0067
        public event Action stateChangeButtonFired;
        public event Action<CoppaCompliance, Exception> exceptionCallback;
#pragma warning restore CS0067
    }

    /// <summary>
    /// Project settings cloud project bind drawer UI wrapper (measured: tests/projects/xrservices, drawer.bind).
    /// </summary>
    [Unbound.EditorFaithful("measured: tests/projects/xrservices (drawer.bind)")]
    public partial class ProjectBindDrawer : IProjectEditorDrawer, IDisposable
    {
        readonly VisualElement m_Root;
        bool m_Disposed;

        public ProjectBindDrawer()
        {
            m_Root = new VisualElement();
            m_Root.Add(new TemplateContainer());
        }

        public VisualElement GetVisualElement() => m_Root;

        public void Dispose()
        {
            if (m_Disposed) return;
            m_Disposed = true;
            stateChangeButtonFired = null;
            exceptionCallback = null;
        }

#pragma warning disable CS0067
        public event Action stateChangeButtonFired;
        public event Action<Exception> exceptionCallback;
#pragma warning restore CS0067
    }
}
