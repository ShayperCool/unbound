using System;
using System.Collections.Generic;
using System.Linq;
using Unbound.UIElements;
using UnityEngine.UIElements;
using Xunit;

// RadioButton, RadioButtonGroup, EnumField and MinMaxSlider. Each test names its source:
//   [doc]    a statement or example of the Unity 6000.0 Manual pages "RadioButton",
//            "RadioButtonGroup", "EnumField", "MinMaxSlider" (UI Toolkit control reference, with
//            their USS class tables) or the Scripting API pages of these types;
//   [choice] Unbound's choice where those pages say nothing (event order, clamping details,
//            display names, defaults). These check Unbound's implementation, not Unity behaviour.
// tests/projects/radiogroups measures radio grouping (tests marked "Measured"); the other values
// here are not measured Unity values.
// Red base: 9dbe3085, where the four types are generated stubs (their members do nothing and
// answer defaults). The file uses only members that exist there, so it compiles on that base.
// The UXML EnumField attribute cases name their own red base, 01e797d8.

namespace UnityEngine.Tests
{
    [Collection("UXML custom controls")]
    public class UitkRadioEnumMinMaxTests
    {
        enum ProbeEnum
        {
            Alpha,
            Beta,
            [InspectorName("Gamma Ray")] Gamma,
            [Obsolete] Old,
        }

        enum OtherEnum
        {
            X,
        }

        enum WideEnum : ulong
        {
            None = 0,
            All = ulong.MaxValue,
        }

        sealed class ClickableRadio : RadioButton
        {
            public void Click() => ToggleValue();
        }

        sealed class RecordingMenu : IGenericMenu
        {
            public readonly List<(string Name, bool Checked, Action Action)> Items = new List<(string, bool, Action)>();
            public bool DroppedDown;
            public void AddItem(string itemName, bool isChecked, Action action) => Items.Add((itemName, isChecked, action));
            public void AddItem(string itemName, bool isChecked, Action<object> action, object data) => Items.Add((itemName, isChecked, () => action(data)));
            public void AddDisabledItem(string itemName, bool isChecked) => Items.Add((itemName, isChecked, null));
            public void AddSeparator(string path) { }
            public void DropDown(Rect position, VisualElement targetElement = null, bool anchored = false) => DroppedDown = true;
        }

        static Panel NewPanel()
        {
            var panel = new Panel(null, ContextType.Player, EventDispatcher.CreateDefault(), null);
            panel.focusController = new FocusController(new VisualElementFocusRing(panel.visualTree));
            return panel;
        }

        // Radio buttons join their group when attached to a panel (tests/projects/radiogroups); a
        // RadioButtonGroup reconciles its buttons on its scheduler.
        static T Attached<T>(Panel panel, T element) where T : VisualElement
        {
            panel.visualTree.Add(element);
            panel.uaScheduler.UpdateScheduledEvents();
            return element;
        }

        static VisualElement Clone(string body)
        {
            var asset = ScriptableObject.CreateInstance<VisualTreeAsset>();
            asset.name = "UitkControlsProbe";
            UxmlImporter.Import("Assets/UI/UitkControlsProbe.uxml", "<ui:UXML xmlns:ui=\"UnityEngine.UIElements\">" + body + "</ui:UXML>", asset);
            var root = new VisualElement();
            asset.CloneTree(root);
            return root;
        }

        /// <summary>The elements of type <typeparamref name="T"/> below <paramref name="root"/>, in
        /// hierarchy order.</summary>
        static List<T> All<T>(VisualElement root) where T : VisualElement
        {
            var found = new List<T>();
            void Walk(VisualElement e)
            {
                foreach (var child in e.hierarchy.Children())
                {
                    if (child is T match) found.Add(match);
                    Walk(child);
                }
            }
            Walk(root);
            return found;
        }

        static void Send(VisualElement target, EventBase evt)
        {
            evt.target = target;
            target.SendEvent(evt);
        }

        // ------------------------------------------------------------------ RadioButton

        // [doc] RadioButton USS class table (unity-radio-button, __label, __input,
        // __checkmark-background, __checkmark, __text; plus unity-base-field) and the
        // "Text"/"Label" attributes of BaseBoolField.
        // Red on 9dbe3085: the stub's ussClassName is null (first Assert.Equal fails).
        [Fact]
        public void RadioButtonHasTheDocumentedUssClasses()
        {
            Assert.Equal("unity-radio-button", RadioButton.ussClassName);
            Assert.Equal("unity-radio-button__label", RadioButton.labelUssClassName);
            Assert.Equal("unity-radio-button__input", RadioButton.inputUssClassName);
            Assert.Equal("unity-radio-button__checkmark-background", RadioButton.checkmarkBackgroundUssClassName);
            Assert.Equal("unity-radio-button__checkmark", RadioButton.checkmarkUssClassName);
            Assert.Equal("unity-radio-button__text", RadioButton.textUssClassName);
            var radio = new RadioButton("Label") { text = "Text" };
            Assert.True(radio.ClassListContains("unity-radio-button"));
            Assert.True(radio.ClassListContains("unity-base-field"));
            Assert.Equal("Label", radio.label);
            Assert.True(radio.labelElement.ClassListContains("unity-radio-button__label"));
            Assert.NotNull(radio.Q(null, "unity-radio-button__input"));
            var background = radio.Q(null, "unity-radio-button__checkmark-background");
            Assert.NotNull(background);
            Assert.NotNull(background.Q(null, "unity-radio-button__checkmark"));
            Assert.Equal("Text", Assert.IsType<Label>(radio.Q(null, "unity-radio-button__text")).text);
        }

        // [choice] A click checks an unchecked radio button; clicking a checked one keeps it checked.
        // Red on 9dbe3085: the stub ToggleValue does nothing and value answers false.
        [Fact]
        public void ClickChecksAndKeepsChecked()
        {
            var radio = new ClickableRadio();
            radio.Click();
            Assert.True(radio.value);
            radio.Click();
            Assert.True(radio.value);
        }

        // [doc] "Otherwise, the panel acts as the default group": checking one radio button of a
        // panel unchecks the others.
        // Red on 9dbe3085: b.value answers false.
        [Fact]
        public void CheckingOneUnchecksTheOthersOfThePanel()
        {
            using var panel = NewPanel();
            var a = new RadioButton("a");
            var b = new RadioButton("b");
            var c = new RadioButton("c");
            panel.visualTree.Add(a);
            panel.visualTree.Add(b);
            panel.visualTree.Add(c);
            a.value = true;
            b.value = true;
            Assert.False(a.value);
            Assert.True(b.value);
            Assert.False(c.value);
        }

        // [doc] "You can use a GroupBox to group RadioButtons": each GroupBox is its own group.
        // Red on 9dbe3085: a2.value answers false.
        [Fact]
        public void GroupBoxesFormSeparateGroups()
        {
            using var panel = NewPanel();
            var root = new VisualElement();
            var first = new GroupBox();
            var second = new GroupBox();
            root.Add(first);
            root.Add(second);
            var a1 = new RadioButton("a1");
            var a2 = new RadioButton("a2");
            var b1 = new RadioButton("b1");
            first.Add(a1);
            first.Add(a2);
            second.Add(b1);
            Attached(panel, root);
            a1.value = true;
            b1.value = true;
            a2.value = true;
            Assert.False(a1.value);
            Assert.True(a2.value);
            Assert.True(b1.value);
        }

        // ------------------------------------------------------------------ RadioButtonGroup

        // [doc] RadioButtonGroup USS class table (unity-radio-button-group, __container) and its
        // constructor example creating the choices.
        // [choice] The created buttons show the choices as their text; a new group's value is -1.
        // Red on 9dbe3085: the stub's ussClassName is null (and the stub constructor creates no
        // radio button).
        [Fact]
        public void ChoicesCreateRadioButtons()
        {
            Assert.Equal("unity-radio-button-group", RadioButtonGroup.ussClassName);
            Assert.Equal("unity-radio-button-group__container", RadioButtonGroup.containerUssClassName);
            var group = new RadioButtonGroup("Options", new List<string> { "A", "B", "C" });
            var radios = All<RadioButton>(group);
            Assert.Equal(new[] { "A", "B", "C" }, radios.Select(r => r.text));
            Assert.Equal(new[] { "A", "B", "C" }, group.choices);
            Assert.True(group.ClassListContains("unity-radio-button-group"));
            Assert.NotNull(group.Q(null, "unity-radio-button-group__container"));
            Assert.All(radios, r => Assert.False(r.value));
            Assert.Equal(-1, group.value);
        }

        // [doc] The value is "the numbering sequence of the option ... starting at 0"; "Selecting one
        // will deselect the others".
        // Red on 9dbe3085: no radio button exists (the checked-state list is empty).
        [Fact]
        public void ValueIsTheIndexOfTheCheckedOption()
        {
            using var panel = NewPanel();
            var group = Attached(panel, new RadioButtonGroup("G", new List<string> { "A", "B", "C" }));
            group.value = 1;
            var radios = All<RadioButton>(group);
            Assert.Equal(new[] { false, true, false }, radios.Select(r => r.value));
            radios[2].value = true;
            Assert.Equal(2, group.value);
            Assert.Equal(new[] { false, false, true }, radios.Select(r => r.value));
        }

        // [doc] The group sends ChangeEvent<int> (the Manual's example registers it).
        // Measured (tests/projects/radiogroups panel.*, rbg3.*): checking an option through value
        // sends its own ChangeEvent<bool> first, then the previous one is unchecked through value;
        // setting the group's value, also through SetValueWithoutNotify, checks and unchecks the
        // options through their value.
        // Red on 9dbe3085: no radio button exists (Assert.Equal(2, radios.Count) fails).
        [Fact]
        public void ChangeEventsOfGroupAndOptions()
        {
            using var panel = NewPanel();
            var group = Attached(panel, new RadioButtonGroup("G", new List<string> { "A", "B" }));
            var radios = All<RadioButton>(group);
            Assert.Equal(2, radios.Count);
            var groupEvents = new List<(int, int)>();
            group.RegisterValueChangedCallback(e => groupEvents.Add((e.previousValue, e.newValue)));
            var radioEvents = new List<string>();
            for (int i = 0; i < radios.Count; i++)
            {
                var radio = radios[i];
                var index = i;
                radio.RegisterValueChangedCallback(e =>
                {
                    if (e.target == radio) radioEvents.Add($"{index}:{e.newValue}");
                });
            }

            radios[0].value = true;
            Assert.Equal(new[] { (-1, 0) }, groupEvents);
            Assert.Equal(new[] { "0:True" }, radioEvents);

            radios[1].value = true;
            Assert.Equal(new[] { (-1, 0), (0, 1) }, groupEvents);
            Assert.Equal(new[] { "0:True", "1:True", "0:False" }, radioEvents);

            group.value = 0;
            Assert.Equal(new[] { (-1, 0), (0, 1), (1, 0) }, groupEvents);
            Assert.Equal(new[] { "0:True", "1:True", "0:False", "0:True", "1:False" }, radioEvents);
            Assert.True(radios[0].value);
            Assert.False(radios[1].value);

            group.SetValueWithoutNotify(1);
            Assert.Equal(3, groupEvents.Count);
            Assert.Equal(new[] { "0:True", "1:True", "0:False", "0:True", "1:False", "1:True", "0:False" }, radioEvents);
            Assert.Equal(new[] { false, true }, radios.Select(r => r.value));
        }

        // [doc] Writing choices "removes existing RadioButton elements, except those added explicitly
        // to hierarchy, and re-creates them to display the new list".
        // [choice] The created buttons come before the explicit ones.
        // Red on 9dbe3085: Add throws InvalidOperationException (the stub contentContainer is null).
        [Fact]
        public void RewritingChoicesKeepsExplicitRadioButtons()
        {
            var group = new RadioButtonGroup("G", new List<string> { "A", "B" });
            group.Add(new RadioButton { text = "X" });
            group.choices = new List<string> { "C" };
            var texts = All<RadioButton>(group).Select(r => r.text).ToList();
            Assert.Equal(2, texts.Count);
            Assert.Contains("C", texts);
            Assert.Contains("X", texts);
            Assert.Equal(new[] { "C", "X" }, texts);
        }

        // Measured (tests/projects/radiogroups rbg2): a checked radio button added to a group that has
        // a value keeps it until the group reconciles its buttons, which unchecks it.
        // Red on 9dbe3085: Add throws InvalidOperationException (the stub contentContainer is null).
        [Fact]
        public void AnAddedCheckedRadioButtonIsUncheckedByTheGroupsValue()
        {
            using var panel = NewPanel();
            var group = Attached(panel, new RadioButtonGroup("G", new List<string> { "A", "B" }));
            group.value = 0;
            group.Add(new RadioButton { text = "X", value = true });
            Assert.Equal(new[] { true, false, true }, All<RadioButton>(group).Select(r => r.value));
            panel.uaScheduler.UpdateScheduledEvents();
            Assert.Equal(0, group.value);
            Assert.Equal(new[] { true, false, false }, All<RadioButton>(group).Select(r => r.value));
        }

        // [doc] UXML tags RadioButtonGroup (label, choices as comma separated values, value) and
        // RadioButton (label, text, value), read by the existing UXML path.
        // Red on 9dbe3085: the stub SetValueWithoutNotify ignores value (group.value answers 0), and
        // the stub ignores choices.
        [Fact]
        public void UxmlCreatesRadioButtonGroupAndRadioButton()
        {
            using var panel = NewPanel();
            var root = Attached(panel, Clone("<ui:RadioButtonGroup label=\"G\" choices=\"A,B,C\" value=\"1\" /><ui:RadioButton label=\"L\" text=\"T\" value=\"true\" />"));
            var group = Assert.IsType<RadioButtonGroup>(root[0]);
            Assert.Equal("G", group.label);
            Assert.Equal(1, group.value);
            Assert.Equal(new[] { false, true, false }, All<RadioButton>(group).Select(r => r.value));
            var radio = Assert.IsType<RadioButton>(root[1]);
            Assert.Equal("L", radio.label);
            Assert.Equal("T", radio.text);
            Assert.True(radio.value);
        }

        // [doc] UXML RadioButton children of a RadioButtonGroup are its options.
        // [choice] The group's value checks the option added later at that index.
        // Red on 9dbe3085: adding the children to the stub (null contentContainer) throws
        // InvalidOperationException, or leaves the group without options if the builder catches it.
        [Fact]
        public void UxmlRadioButtonChildrenJoinTheGroup()
        {
            using var panel = NewPanel();
            var root = Attached(panel, Clone("<ui:RadioButtonGroup value=\"1\"><ui:RadioButton text=\"A\" /><ui:RadioButton text=\"B\" /></ui:RadioButtonGroup>"));
            var group = Assert.IsType<RadioButtonGroup>(root[0]);
            var radios = All<RadioButton>(group);
            Assert.Equal(new[] { "A", "B" }, radios.Select(r => r.text));
            Assert.Equal(new[] { false, true }, radios.Select(r => r.value));
            radios[0].value = true;
            Assert.Equal(0, group.value);
            Assert.False(radios[1].value);
        }

        // ------------------------------------------------------------------ EnumField

        // [doc] EnumField USS class table (unity-enum-field, __text, __arrow, __label, __input).
        // Red on 9dbe3085: the stub's ussClassName is null.
        [Fact]
        public void EnumFieldHasTheDocumentedUssClasses()
        {
            Assert.Equal("unity-enum-field", EnumField.ussClassName);
            Assert.Equal("unity-enum-field__text", EnumField.textUssClassName);
            Assert.Equal("unity-enum-field__arrow", EnumField.arrowUssClassName);
            Assert.Equal("unity-enum-field__label", EnumField.labelUssClassName);
            Assert.Equal("unity-enum-field__input", EnumField.inputUssClassName);
            var field = new EnumField("L", ProbeEnum.Beta);
            Assert.True(field.ClassListContains("unity-enum-field"));
            Assert.True(field.ClassListContains("unity-base-field"));
            Assert.True(field.labelElement.ClassListContains("unity-enum-field__label"));
            var input = field.Q(null, "unity-enum-field__input");
            Assert.NotNull(input);
            Assert.NotNull(input.Q(null, "unity-enum-field__text"));
            Assert.NotNull(input.Q(null, "unity-enum-field__arrow"));
        }

        // [doc] The constructor value is "Also used to detect Enum type"; Init "Initializes the
        // EnumField with a default value, and initializes its underlying type"; text "Return the text
        // value of the currently selected enum".
        // [choice] The text is the InspectorName, else the declared name; an empty field shows "".
        // Red on 9dbe3085: the stub constructor leaves value null.
        [Fact]
        public void ConstructorInitValueAndText()
        {
            var field = new EnumField("L", ProbeEnum.Beta);
            Assert.Equal((Enum)ProbeEnum.Beta, field.value);
            Assert.Equal("Beta", field.text);
            field.value = ProbeEnum.Alpha;
            Assert.Equal("Alpha", field.text);
            field.Init(ProbeEnum.Gamma);
            Assert.Equal((Enum)ProbeEnum.Gamma, field.value);
            Assert.Equal("Gamma Ray", field.text);

            var empty = new EnumField();
            Assert.Null(empty.value);
            Assert.Equal(string.Empty, empty.text);
            empty.Init(ProbeEnum.Beta);
            Assert.Equal((Enum)ProbeEnum.Beta, empty.value);
            Assert.Equal("Beta", empty.text);
        }

        // [doc] "Makes a dropdown for switching between enum values"; Init's includeObsoleteValues:
        // "Set to true to display obsolete values as choices".
        // [choice] Item texts as above, in declaration order; the current value is checked.
        // An obsolete value reads "<name> (Obsolete)", as the enum data Unity's EnumField uses
        // names it (UnityCsReference 6000.0 EnumDataUtility).
        // Red on 9dbe3085: the stub ShowMenu adds no item.
        [Fact]
        public void MenuListsTheEnumValues()
        {
            var menu = new RecordingMenu();
            var field = new EnumField("L", ProbeEnum.Beta) { createMenuCallback = () => menu };
            field.ShowMenu();
            Assert.Equal(new[] { "Alpha", "Beta", "Gamma Ray" }, menu.Items.Select(i => i.Name));
            Assert.Equal(new[] { false, true, false }, menu.Items.Select(i => i.Checked));
            Assert.True(menu.DroppedDown);

            var withObsolete = new RecordingMenu();
            var obsoleteField = new EnumField { createMenuCallback = () => withObsolete };
            obsoleteField.Init(ProbeEnum.Alpha, true);
            obsoleteField.ShowMenu();
            Assert.Equal(new[] { "Alpha", "Beta", "Gamma Ray", "Old (Obsolete)" }, withObsolete.Items.Select(i => i.Name));
        }

        // [doc] Choosing in the dropdown sets the value; the field sends ChangeEvent<Enum> (the
        // Manual's example registers it).
        // Red on 9dbe3085: the menu has no item (Assert.Equal(3, menu.Items.Count) fails).
        [Fact]
        public void ChoosingAMenuItemSetsTheValueWithAChangeEvent()
        {
            using var panel = NewPanel();
            var menu = new RecordingMenu();
            var field = new EnumField("L", ProbeEnum.Beta) { createMenuCallback = () => menu };
            panel.visualTree.Add(field);
            var events = new List<(Enum, Enum)>();
            field.RegisterValueChangedCallback(e => events.Add((e.previousValue, e.newValue)));
            field.ShowMenu();
            Assert.Equal(3, menu.Items.Count);
            menu.Items[2].Action();
            Assert.Equal((Enum)ProbeEnum.Gamma, field.value);
            Assert.Equal("Gamma Ray", field.text);
            Assert.Equal(new[] { ((Enum)ProbeEnum.Beta, (Enum)ProbeEnum.Gamma) }, events);
        }

        // Measured (Unity 6000.0.71f1, tests/projects/uitkruntimecontrols ef.wrongType.*): assigning
        // a value of another enum type does not throw and leaves text empty; unmeasured families
        // retain the earlier ArgumentException.
        [Fact]
        public void ValueOfAnotherEnumTypeThrows()
        {
            var field = new EnumField("L", ProbeEnum.Beta);
            if (Unbound.Runtime.Compat.UitkRuntimeControlsMeasured)
            {
                field.value = OtherEnum.X;
                Assert.Equal((Enum)OtherEnum.X, field.value);
                Assert.Equal(string.Empty, field.text);
            }
            else
            {
                Assert.Throws<ArgumentException>(() => field.value = OtherEnum.X);
            }
        }

        // [doc] The Manual's UXML example (<EnumField label=... name=... include-obsolete-values=...>)
        // then Init from C#.
        // Red on 9dbe3085: the stub Init does nothing, so value stays null (the first failing
        // assertion is the one on value).
        [Fact]
        public void UxmlCreatesEnumField()
        {
            var root = Clone("<ui:EnumField label=\"UXML Field\" name=\"the-uxml-field\" include-obsolete-values=\"false\" />");
            var field = Assert.IsType<EnumField>(root[0]);
            Assert.Equal("UXML Field", field.label);
            Assert.Equal("the-uxml-field", field.name);
            field.Init(ProbeEnum.Gamma);
            Assert.Equal((Enum)ProbeEnum.Gamma, field.value);
            Assert.Equal("Gamma Ray", field.text);
        }

        // UXML EnumField attributes `type`, `value` and `include-obsolete-values` (the EnumField
        // attribute descriptions of the 6000.0 API metadata; `value` is the documented inherited
        // BaseField attribute). Red base for these cases: 01e797d8, where the builder ignored all
        // three silently (the field stayed untyped and nothing was logged). They use only members
        // that exist there, so the file still compiles on it.

        /// <summary>The ProbeEnum type as a UXML `type` attribute: "Namespace.Type, Assembly".</summary>
        static readonly string ProbeEnumType = typeof(ProbeEnum).FullName + ", " + typeof(ProbeEnum).Assembly.GetName().Name;
        static readonly string WideEnumType = typeof(WideEnum).FullName + ", " + typeof(WideEnum).Assembly.GetName().Name;

        /// <summary>The errors and exceptions logged while <paramref name="action"/> runs that mention
        /// this file's UXML document (other tests may log at the same time).</summary>
        static List<string> Errors(Action action)
        {
            var logs = new List<string>();
            Application.LogCallback capture = (message, stack, type) =>
            {
                if ((type == LogType.Error || type == LogType.Exception) && message != null && message.Contains("UitkControlsProbe"))
                    lock (logs) logs.Add(message);
            };
            Application.logMessageReceived += capture;
            try { action(); }
            finally { Application.logMessageReceived -= capture; }
            return logs;
        }

        // [doc] Init "Initializes the EnumField with a default value, and initializes its underlying
        // type"; the attributes take effect whatever their order in the file.
        // [choice] `type` as an assembly-qualified name; `value` as a declared name.
        // Red on 01e797d8: a.value is null (the first Assert.Equal fails).
        [Fact]
        public void UxmlTypeAndValueInitializeEnumFieldInEitherOrder()
        {
            VisualElement root = null;
            var errors = Errors(() => root = Clone(
                $"<ui:EnumField name=\"a\" type=\"{ProbeEnumType}\" value=\"Gamma\" />"
                + $"<ui:EnumField name=\"b\" value=\"Beta\" type=\"{ProbeEnumType}\" />"));
            var a = Assert.IsType<EnumField>(root[0]);
            var b = Assert.IsType<EnumField>(root[1]);
            Assert.Equal((Enum)ProbeEnum.Gamma, a.value);
            Assert.Equal("Gamma Ray", a.text);
            Assert.Equal((Enum)ProbeEnum.Beta, b.value);
            Assert.Equal("Beta", b.text);
            var menu = new RecordingMenu();
            a.createMenuCallback = () => menu;
            a.ShowMenu();
            Assert.Equal(new[] { "Alpha", "Beta", "Gamma Ray" }, menu.Items.Select(i => i.Name));
            Assert.Equal(new[] { false, false, true }, menu.Items.Select(i => i.Checked));
            Assert.Empty(errors);
        }

        // [doc] Init's includeObsoleteValues: "Set to true to display obsolete values as choices".
        // [choice] The attribute is read as the builder reads other booleans; absent means false.
        // Red on 01e797d8: obsolete.text is "" (the field is untyped; the first Assert.Equal fails).
        [Fact]
        public void UxmlIncludeObsoleteValuesShowsObsoleteChoices()
        {
            VisualElement root = null;
            var errors = Errors(() => root = Clone(
                $"<ui:EnumField name=\"obsolete\" include-obsolete-values=\"true\" value=\"Old\" type=\"{ProbeEnumType}\" />"
                + $"<ui:EnumField name=\"plain\" type=\"{ProbeEnumType}\" value=\"Alpha\" />"));
            var obsolete = Assert.IsType<EnumField>(root[0]);
            var plain = Assert.IsType<EnumField>(root[1]);
            Assert.Equal("Old (Obsolete)", obsolete.text);
            var obsoleteMenu = new RecordingMenu();
            obsolete.createMenuCallback = () => obsoleteMenu;
            obsolete.ShowMenu();
            Assert.Equal(new[] { "Alpha", "Beta", "Gamma Ray", "Old (Obsolete)" }, obsoleteMenu.Items.Select(i => i.Name));
            Assert.Equal(new[] { false, false, false, true }, obsoleteMenu.Items.Select(i => i.Checked));
            var plainMenu = new RecordingMenu();
            plain.createMenuCallback = () => plainMenu;
            plain.ShowMenu();
            Assert.Equal(new[] { "Alpha", "Beta", "Gamma Ray" }, plainMenu.Items.Select(i => i.Name));
            Assert.Empty(errors);
        }

        // [choice] Unsupported content fails loudly: a `type` that is not loaded, or is not an enum,
        // logs one error naming the attribute and the element, and the field stays untyped.
        // Red on 01e797d8: nothing is logged (the first Assert.Single fails).
        [Fact]
        public void UxmlUnresolvableEnumTypeLogsOneError()
        {
            VisualElement missingRoot = null;
            var missingErrors = Errors(() => missingRoot = Clone("<ui:EnumField type=\"No.Such.ProbeEnum, NoSuchAssembly\" value=\"Beta\" />"));
            var missing = Assert.Single(missingErrors);
            Assert.Contains("EnumField", missing);
            Assert.Contains("'type'", missing);
            Assert.Contains("No.Such.ProbeEnum", missing);
            Assert.Null(Assert.IsType<EnumField>(missingRoot[0]).value);

            VisualElement notEnumRoot = null;
            var notEnumErrors = Errors(() => notEnumRoot = Clone("<ui:EnumField type=\"System.String\" />"));
            var notEnum = Assert.Single(notEnumErrors);
            Assert.Contains("EnumField", notEnum);
            Assert.Contains("'type'", notEnum);
            Assert.Null(Assert.IsType<EnumField>(notEnumRoot[0]).value);
        }

        // Measured (Unity 6000.0.71f1, tests/projects/uitkruntimecontrols uxml.efBadVal.*): an
        // unrecognized `value` leaves the field typed with null value and empty text; unmeasured
        // families retain the earlier error log and zero-value fallback.
        [Fact]
        public void UxmlUnknownEnumValueLogsOneError()
        {
            VisualElement root = null;
            var errors = Errors(() => root = Clone($"<ui:EnumField type=\"{ProbeEnumType}\" value=\"Delta\" />"));
            var field = Assert.IsType<EnumField>(root[0]);
            if (Unbound.Runtime.Compat.UitkRuntimeControlsMeasured)
            {
                Assert.Empty(errors);
                Assert.Equal(typeof(ProbeEnum), field.type);
                Assert.Null(field.value);
                Assert.Equal(string.Empty, field.text);
            }
            else
            {
                var error = Assert.Single(errors);
                Assert.Contains("EnumField", error);
                Assert.Contains("'value'", error);
                Assert.Contains("Delta", error);
                Assert.Equal((Enum)ProbeEnum.Alpha, field.value);
            }
        }

        // [choice] A `value` without a `type` cannot be read; it logs one error naming the attribute
        // and the element, and the field stays untyped.
        // Red on 01e797d8: nothing is logged (Assert.Single fails).
        [Fact]
        public void UxmlEnumValueWithoutTypeLogsOneError()
        {
            VisualElement root = null;
            var errors = Errors(() => root = Clone("<ui:EnumField value=\"Beta\" />"));
            var error = Assert.Single(errors);
            Assert.Contains("EnumField", error);
            Assert.Contains("'value'", error);
            Assert.Contains("'type'", error);
            Assert.Null(Assert.IsType<EnumField>(root[0]).value);
        }

        // [doc] The Manual's pattern: UXML without a type (include-obsolete-values set), then Init
        // from C#. It must log no error.
        // Regression guard, green on 01e797d8 (nothing was logged there). Its red is a mutation:
        // the case fails if the builder reports a missing `type` when no `value` is given, or
        // reports `include-obsolete-values` without a `type`.
        [Fact]
        public void UxmlEnumFieldWithoutTypeThenInitLogsNoError()
        {
            EnumField field = null;
            var errors = Errors(() =>
            {
                var root = Clone("<ui:EnumField label=\"UXML Field\" name=\"the-uxml-field\" include-obsolete-values=\"false\" />");
                field = Assert.IsType<EnumField>(root[0]);
                field.Init(ProbeEnum.Beta);
            });
            Assert.Empty(errors);
            Assert.Equal((Enum)ProbeEnum.Beta, field.value);
            Assert.Equal("Beta", field.text);
        }

        // Measured (Unity 6000.0.71f1, tests/projects/uitkruntimecontrols uxml.efLowerVal.*):
        // EnumField `value` parsing is case-sensitive (accepting integers and exact names);
        // unmeasured families retain case-insensitive parsing.
        [Fact]
        public void UxmlEnumValueIgnoresCaseAndAcceptsNumbers()
        {
            VisualElement root = null;
            var errors = Errors(() => root = Clone(
                $"<ui:EnumField name=\"a\" type=\"{ProbeEnumType}\" value=\"gamma\" />"
                + $"<ui:EnumField name=\"b\" type=\"{ProbeEnumType}\" value=\"BETA\" />"
                + $"<ui:EnumField name=\"c\" type=\"{ProbeEnumType}\" value=\"1\" />"));
            var a = Assert.IsType<EnumField>(root[0]);
            if (Unbound.Runtime.Compat.UitkRuntimeControlsMeasured)
            {
                Assert.Null(a.value);
                Assert.Equal(string.Empty, a.text);
                Assert.Null(Assert.IsType<EnumField>(root[1]).value);
                Assert.Equal((Enum)ProbeEnum.Beta, Assert.IsType<EnumField>(root[2]).value);
                Assert.Empty(errors);
            }
            else
            {
                Assert.Equal((Enum)ProbeEnum.Gamma, a.value);
                Assert.Equal("Gamma Ray", a.text);
                Assert.Equal((Enum)ProbeEnum.Beta, Assert.IsType<EnumField>(root[1]).value);
                Assert.Equal((Enum)ProbeEnum.Beta, Assert.IsType<EnumField>(root[2]).value);
                Assert.Empty(errors);
            }
        }

        // [choice] A member whose value lies outside Int32 (here a ulong) is still applied by name,
        // with no error and no exception out of CloneTree. Red at b1124616: the builder's Int32
        // conversion throws OverflowException out of CloneTree (root stays null).
        [Fact]
        public void UxmlEnumValueOutsideInt32IsApplied()
        {
            VisualElement root = null;
            var errors = Errors(() => root = Clone($"<ui:EnumField name=\"w\" type=\"{WideEnumType}\" value=\"All\" />"));
            Assert.NotNull(root);
            Assert.Equal((Enum)WideEnum.All, Assert.IsType<EnumField>(root[0]).value);
            Assert.Empty(errors);
        }

        // [choice] A `value` without a `type` on a field its constructor already typed (an
        // [UxmlElement] subclass) is read against that type; a value the type cannot read logs one
        // error naming the attribute and the element, and the field keeps its value. (A field with
        // no type still logs the missing `type`: UxmlEnumValueWithoutTypeLogsOneError.)
        // Red on 85fcc53e (own red base): the builder reported the missing `type` and left the
        // constructor's value, so typed.value is Second (the first Assert.Equal fails).
        [Fact]
        public void UxmlEnumValueWithoutTypeUsesTheFieldsExistingType()
        {
            VisualElement root = null;
            var errors = Errors(() => root = Clone(
                "<UitkEnumFieldProbes.TypedProbeEnumField name=\"typed\" value=\"Third\" />"
                + "<UitkEnumFieldProbes.TypedProbeEnumField name=\"bad\" value=\"Nope\" />"));
            var typed = Assert.IsType<global::UitkEnumFieldProbes.TypedProbeEnumField>(root[0]);
            Assert.Equal((Enum)global::UitkEnumFieldProbes.TypedProbeChoice.Third, typed.value);
            Assert.Equal("Third", typed.text);
            var bad = Assert.IsType<global::UitkEnumFieldProbes.TypedProbeEnumField>(root[1]);
            Assert.Equal((Enum)global::UitkEnumFieldProbes.TypedProbeChoice.Second, bad.value);
            var error = Assert.Single(errors);
            Assert.Contains("TypedProbeEnumField", error);
            Assert.Contains("'value'", error);
            Assert.Contains("Nope", error);
            Assert.Contains(typeof(global::UitkEnumFieldProbes.TypedProbeChoice).FullName, error);
        }

        // ------------------------------------------------------------------ MinMaxSlider

        // [doc] MinMaxSlider USS class table (unity-min-max-slider, __label, __input, __tracker,
        // __dragger, __min-thumb, __max-thumb, --movable).
        // Red on 9dbe3085: the stub's ussClassName is null.
        [Fact]
        public void MinMaxSliderHasTheDocumentedUssClasses()
        {
            Assert.Equal("unity-min-max-slider", MinMaxSlider.ussClassName);
            Assert.Equal("unity-min-max-slider__label", MinMaxSlider.labelUssClassName);
            Assert.Equal("unity-min-max-slider__input", MinMaxSlider.inputUssClassName);
            Assert.Equal("unity-min-max-slider__tracker", MinMaxSlider.trackerUssClassName);
            Assert.Equal("unity-min-max-slider__dragger", MinMaxSlider.draggerUssClassName);
            Assert.Equal("unity-min-max-slider__min-thumb", MinMaxSlider.minThumbUssClassName);
            Assert.Equal("unity-min-max-slider__max-thumb", MinMaxSlider.maxThumbUssClassName);
            Assert.Equal("unity-min-max-slider--movable", MinMaxSlider.movableUssClassName);
            var slider = new MinMaxSlider("L", 0, 20, -10, 40);
            Assert.True(slider.ClassListContains("unity-min-max-slider"));
            Assert.True(slider.ClassListContains("unity-base-field"));
            Assert.True(slider.labelElement.ClassListContains("unity-min-max-slider__label"));
            Assert.NotNull(slider.Q(null, "unity-min-max-slider__input"));
            Assert.NotNull(slider.Q(null, "unity-min-max-slider__tracker"));
            Assert.Same(slider.dragElement, slider.Q(null, "unity-min-max-slider__dragger"));
            Assert.Same(slider.dragMinThumb, slider.Q(null, "unity-min-max-slider__min-thumb"));
            Assert.Same(slider.dragMaxThumb, slider.Q(null, "unity-min-max-slider__max-thumb"));
        }

        // [doc] Constructor parameters: "The minimum value in the range to be represented. The maximum
        // value in the range to be represented. The minimum value of the slider limit. The maximum
        // value of the slider limit."; range "Returns the range of the low/high limits".
        // [choice] MinMaxSlider() uses the label constructor's parameter defaults.
        // Red on 9dbe3085: the stub value answers (0, 0).
        [Fact]
        public void ConstructorsSetValueAndLimits()
        {
            var slider = new MinMaxSlider("L", 0, 20, -10, 40);
            Assert.Equal(new Vector2(0, 20), slider.value);
            Assert.Equal(0f, slider.minValue);
            Assert.Equal(20f, slider.maxValue);
            Assert.Equal(-10f, slider.lowLimit);
            Assert.Equal(40f, slider.highLimit);
            Assert.Equal(50f, slider.range);

            var unlabelled = new MinMaxSlider(2, 3, 0, 5);
            Assert.Equal(new Vector2(2, 3), unlabelled.value);
            Assert.Equal(0f, unlabelled.lowLimit);
            Assert.Equal(5f, unlabelled.highLimit);

            var plain = new MinMaxSlider();
            Assert.Equal(new Vector2(0, 10), plain.value);
            Assert.Equal(float.MinValue, plain.lowLimit);
            Assert.Equal(float.MaxValue, plain.highLimit);
        }

        // [doc] The range is selected "within a specified minimum and maximum range": both bounds stay
        // within the limits, also when a limit changes.
        // [choice] The higher bound never goes below the lower one; moving one bound past the other
        // moves the other along.
        // Red on 9dbe3085: the stub value answers (0, 0).
        [Fact]
        public void ValueIsClampedToTheLimits()
        {
            var slider = new MinMaxSlider("L", 0, 20, -10, 40);
            slider.value = new Vector2(-100, 100);
            Assert.Equal(new Vector2(-10, 40), slider.value);
            slider.value = new Vector2(0, 20);
            slider.lowLimit = 5;
            Assert.Equal(new Vector2(5, 20), slider.value);
            slider.highLimit = 10;
            Assert.Equal(new Vector2(5, 10), slider.value);

            slider.minValue = 50;
            Assert.Equal(new Vector2(10, 10), slider.value);
            slider.value = new Vector2(6, 8);
            slider.maxValue = -5;
            if (Unbound.Runtime.Compat.UitkRuntimeControlsMeasured)
            {
                // Measured (Unity 6000.0.71f1, tests/projects/uitkruntimecontrols mm.clamp.*):
                // double ClampValues across value and SetValueWithoutNotify yields (5, 6) from
                // (6, -5) and (7, 9) from (9, 7).
                Assert.Equal(new Vector2(5, 6), slider.value);
                slider.value = new Vector2(9, 7);
                Assert.Equal(new Vector2(7, 9), slider.value);
            }
            else
            {
                Assert.Equal(new Vector2(5, 5), slider.value);
                slider.value = new Vector2(9, 7);
                Assert.Equal(new Vector2(9, 9), slider.value);
            }
        }

        // [doc] The slider sends ChangeEvent<Vector2> (the Manual's example registers it).
        // [choice] A limit change that clamps the value sends one; SetValueWithoutNotify sends none.
        // Red on 9dbe3085: the stub value setter sends no event.
        [Fact]
        public void ChangeEventsCarryTheClampedValue()
        {
            using var panel = NewPanel();
            var slider = new MinMaxSlider("L", 0, 20, -10, 40);
            panel.visualTree.Add(slider);
            var events = new List<(Vector2, Vector2)>();
            slider.RegisterValueChangedCallback(e => events.Add((e.previousValue, e.newValue)));
            slider.value = new Vector2(5, 300);
            Assert.Equal(new[] { (new Vector2(0, 20), new Vector2(5, 40)) }, events);
            slider.lowLimit = 10;
            Assert.Equal((new Vector2(5, 40), new Vector2(10, 40)), events.Last());
            slider.SetValueWithoutNotify(new Vector2(12, 14));
            slider.value = new Vector2(12, 14);
            Assert.Equal(2, events.Count);
        }

        // [doc] Scripting API remarks: the slider "cycles through the navigation states when a
        // NavigationSubmitEvent is received": minimum thumb, maximum thumb, middle bar, then default
        // navigation; the controlled element has the movable class; a move "aligns with the
        // slider's direction" adjusts the minimum, the maximum, or both.
        // [choice] The step is the power of ten nearest 1% of the limits' range (here 1).
        // Red on 9dbe3085: the stub dragMinThumb is null (NullReferenceException).
        [Fact]
        public void NavigationCyclesThroughThumbsAndMovesThem()
        {
            using var panel = NewPanel();
            var slider = new MinMaxSlider("L", 0, 20, -10, 40);
            panel.visualTree.Add(slider);
            string movable = "unity-min-max-slider--movable";
            void Submit()
            {
                using var e = NavigationSubmitEvent.GetPooled();
                Send(slider, e);
            }
            void Move(NavigationMoveEvent.Direction direction)
            {
                using var e = NavigationMoveEvent.GetPooled(direction);
                Send(slider, e);
            }
            bool[] State() => new[]
            {
                slider.dragMinThumb.ClassListContains(movable),
                slider.dragMaxThumb.ClassListContains(movable),
                slider.dragElement.ClassListContains(movable),
            };

            Submit();
            Assert.Equal(new[] { true, false, false }, State());
            Move(NavigationMoveEvent.Direction.Right);
            Assert.Equal(new Vector2(1, 20), slider.value);
            Submit();
            Assert.Equal(new[] { false, true, false }, State());
            Move(NavigationMoveEvent.Direction.Left);
            Assert.Equal(new Vector2(1, 19), slider.value);
            Submit();
            if (Unbound.Runtime.Compat.UitkRuntimeControlsMeasured)
                Assert.Equal(new[] { true, true, true }, State());
            else
                Assert.Equal(new[] { false, false, true }, State());
            Move(NavigationMoveEvent.Direction.Left);
            Assert.Equal(new Vector2(0, 18), slider.value);
            Submit();
            Assert.Equal(new[] { false, false, false }, State());
            Move(NavigationMoveEvent.Direction.Right);
            Assert.Equal(new Vector2(0, 18), slider.value);
        }

        [Fact]
        public void MeasuredEnumFieldAndMinMaxSliderControls()
        {
            if (!Unbound.Runtime.Compat.UitkRuntimeControlsMeasured) return;

            // EnumField: plain TextElement, input pickingMode Ignore, untyped value keeps text empty,
            // ShowMenu no-ops when untyped, mixed value toggles both label and mixed classes.
            var empty = new EnumField();
            var input = empty.Q(null, EnumField.inputUssClassName);
            var textEl = input.Q(null, EnumField.textUssClassName);
            Assert.Equal(typeof(TextElement), textEl.GetType());
            Assert.Equal(PickingMode.Ignore, input.pickingMode);
            empty.value = ProbeEnum.Beta;
            Assert.Equal((Enum)ProbeEnum.Beta, empty.value);
            Assert.Equal(string.Empty, empty.text);
            int menuCalls = 0;
            empty.createMenuCallback = () => { menuCalls++; return new RecordingMenu(); };
            empty.ShowMenu();
            Assert.Equal(0, menuCalls);

            var mixed = new EnumField("M", ProbeEnum.Alpha) { showMixedValue = true };
            Assert.Equal(BaseField<Enum>.mixedValueString, mixed.text);
            var mixedText = mixed.Q(null, EnumField.textUssClassName);
            Assert.True(mixedText.ClassListContains(EnumField.labelUssClassName));
            Assert.True(mixedText.ClassListContains(BaseField<Enum>.mixedValueLabelUssClassName));
            var mixedMenu = new RecordingMenu();
            mixed.createMenuCallback = () => mixedMenu;
            mixed.ShowMenu();
            Assert.Equal(3, mixedMenu.Items.Count);
            // Measured (Unity 6000.0.71f1, tests/projects/uitkruntimecontrols ef.mixed.menuCheckedCount):
            // ShowMenu still marks IndexOf(rawValue) checked while showMixedValue is true.
            Assert.Equal(new[] { true, false, false }, mixedMenu.Items.Select(item => item.Checked));
            mixed.showMixedValue = false;
            Assert.Equal("Alpha", mixed.text);
            Assert.False(mixedText.ClassListContains(EnumField.labelUssClassName));
            Assert.False(mixedText.ClassListContains(BaseField<Enum>.mixedValueLabelUssClassName));

            // Toggling includeObsoleteValues after Init refreshes entries and display text.
            var obsToggle = new EnumField("O", ProbeEnum.Alpha);
            obsToggle.value = ProbeEnum.Old;
            Assert.Equal(string.Empty, obsToggle.text);
            obsToggle.includeObsoleteValues = true;
            Assert.Equal("Old (Obsolete)", obsToggle.text);
            var obsMenu = new RecordingMenu();
            obsToggle.createMenuCallback = () => obsMenu;
            obsToggle.ShowMenu();
            Assert.Equal(4, obsMenu.Items.Count);

            // MinMaxSlider: constructor matches Unity 6000.0.71f1 single-pass ClampValues on inverted
            // out-of-range bounds (tests/projects/uitkruntimecontrols mm.ctor.invHi / invLo).
            var invHi = new MinMaxSlider("InvHi", 50f, 10f, 5f, 10f);
            Assert.Equal(new Vector2(10f, 50f), invHi.value);
            var invLo = new MinMaxSlider("InvLo", 6f, -5f, 5f, 10f);
            Assert.Equal(new Vector2(-5f, 6f), invLo.value);

            // MinMaxSlider: degenerate limits (equal limits, infinite span default, pre-layout,
            // zero-width click/drag) must never produce NaN in value or inline styles.
            using (var degPanel = NewPanel())
            {
                var eq = new MinMaxSlider("Eq", 5f, 5f, 5f, 5f);
                var wide = new MinMaxSlider();
                var pre = new MinMaxSlider("Pre", 2f, 8f, 0f, 10f);
                degPanel.visualTree.Add(eq);
                degPanel.visualTree.Add(wide);
                degPanel.visualTree.Add(pre);
                // Pre-layout value update must not write NaN styles.
                pre.value = new Vector2(3f, 7f);
                eq.value = new Vector2(5f, 5f);
                wide.value = new Vector2(0f, float.MaxValue);
                Assert.False(float.IsNaN(pre.dragElement.style.left.value.value));
                Assert.False(float.IsNaN(pre.dragElement.style.width.value.value));
                Assert.False(float.IsNaN(eq.dragElement.style.left.value.value));
                Assert.False(float.IsNaN(wide.dragElement.style.left.value.value));
                // Pointer click on zero-width slider leaves value finite and unchanged.
                var preInput = pre.Q(null, MinMaxSlider.inputUssClassName);
                using (var down = PointerDownEvent.GetPooled(new Event { type = EventType.MouseDown, button = 0, mousePosition = new Vector2(5f, 5f) }))
                {
                    down.target = preInput;
                    preInput.SendEvent(down);
                }
                Assert.Equal(new Vector2(3f, 7f), pre.value);
                degPanel.ApplyStyles();
                degPanel.ValidateLayout();
                Assert.False(float.IsNaN(eq.dragElement.style.left.value.value));
                Assert.False(float.IsNaN(wide.dragElement.style.left.value.value));
            }

            // MinMaxSlider: named children, crossed-limit ArgumentException, mixed keeps dragger,
            // FocusIn/Blur navigation state, tracker click and UXML min-value-only defaults max to 0.
            var slider = new MinMaxSlider("S", 20, 60, 0, 100);
            Assert.Equal("unity-tracker", slider.Q(null, MinMaxSlider.trackerUssClassName).name);
            Assert.Equal("unity-dragger", slider.dragElement.name);
            Assert.Equal("unity-thumb-min", slider.dragMinThumb.name);
            Assert.Equal("unity-thumb-max", slider.dragMaxThumb.name);
            Assert.Equal(PickingMode.Position, slider.dragElement.pickingMode);

            var loEx = Assert.Throws<ArgumentException>(() => slider.lowLimit = 150);
            Assert.Equal("lowLimit is greater than highLimit", loEx.Message);
            var hiEx = Assert.Throws<ArgumentException>(() => slider.highLimit = -5);
            Assert.Equal("highLimit is smaller than lowLimit", hiEx.Message);

            slider.showMixedValue = true;
            Assert.NotNull(slider.dragElement.parent);
            slider.showMixedValue = false;

            using var panel = NewPanel();
            panel.visualTree.style.width = 200;
            panel.visualTree.style.height = 100;
            var mmInput = slider.Q(null, MinMaxSlider.inputUssClassName);
            mmInput.style.width = 200;
            mmInput.style.height = 20;
            slider.dragElement.style.position = Position.Absolute;
            slider.dragMinThumb.style.position = Position.Absolute;
            slider.dragMinThumb.style.width = 10;
            slider.dragMaxThumb.style.position = Position.Absolute;
            slider.dragMaxThumb.style.width = 10;
            slider.dragMinThumb.style.height = 20;
            slider.dragMaxThumb.style.height = 20;
            slider.dragElement.style.height = 20;
            panel.visualTree.Add(slider);
            panel.ApplyStyles();
            panel.ValidateLayout();
            panel.ApplyStyles();
            panel.ValidateLayout();

            // Dragging minThumb, maxThumb, and middle dragger updates the corresponding bounds.
            void SendPointer(EventType type, Vector2 pos, Vector2 delta = default)
            {
                EventBase evt = type switch
                {
                    EventType.MouseDown => PointerDownEvent.GetPooled(new Event { type = type, button = 0, mousePosition = pos, clickCount = 1 }),
                    EventType.MouseUp => PointerUpEvent.GetPooled(new Event { type = type, button = 0, mousePosition = pos }),
                    _ => PointerMoveEvent.GetPooled(new Event { type = type, button = 0, mousePosition = pos, delta = delta }),
                };
                using (evt)
                {
                    evt.target = mmInput;
                    mmInput.SendEvent(evt);
                }
            }
            var minCenter = slider.dragMinThumb.worldBound.center;
            SendPointer(EventType.MouseMove, minCenter);
            SendPointer(EventType.MouseDown, minCenter);
            SendPointer(EventType.MouseDrag, minCenter + new Vector2(20f, 0f), new Vector2(20f, 0f));
            SendPointer(EventType.MouseUp, minCenter + new Vector2(20f, 0f));
            Assert.Equal(30f, slider.minValue, 3);
            Assert.Equal(60f, slider.maxValue, 3);

            var maxCenter = slider.dragMaxThumb.worldBound.center;
            SendPointer(EventType.MouseMove, maxCenter);
            SendPointer(EventType.MouseDown, maxCenter);
            SendPointer(EventType.MouseDrag, maxCenter + new Vector2(20f, 0f), new Vector2(20f, 0f));
            SendPointer(EventType.MouseUp, maxCenter + new Vector2(20f, 0f));
            Assert.Equal(30f, slider.minValue, 3);
            Assert.Equal(70f, slider.maxValue, 3);

            var midCenter = slider.dragElement.worldBound.center;
            SendPointer(EventType.MouseMove, midCenter);
            SendPointer(EventType.MouseDown, midCenter);
            SendPointer(EventType.MouseDrag, midCenter + new Vector2(10f, 0f), new Vector2(10f, 0f));
            SendPointer(EventType.MouseUp, midCenter + new Vector2(10f, 0f));
            Assert.Equal(35f, slider.minValue, 3);
            Assert.Equal(75f, slider.maxValue, 3);

            // Reset before tracker click controls.
            slider.value = new Vector2(20f, 60f);
            panel.ApplyStyles();
            panel.ValidateLayout();

            // Clicking tracker left of dragger moves minValue; clicking right moves maxValue.
            var trackerRect = mmInput.worldBound;
            using (var down = PointerDownEvent.GetPooled(new Event { type = EventType.MouseDown, button = 0, mousePosition = new Vector2(trackerRect.xMin + 10, trackerRect.center.y) }))
            {
                down.target = mmInput;
                mmInput.SendEvent(down);
            }
            Assert.True(slider.minValue < 20f);
            using (var down = PointerDownEvent.GetPooled(new Event { type = EventType.MouseDown, button = 0, mousePosition = new Vector2(trackerRect.xMax - 10, trackerRect.center.y) }))
            {
                down.target = mmInput;
                mmInput.SendEvent(down);
            }
            Assert.True(slider.maxValue > 60f);

            slider.Blur();
            Assert.False(slider.dragMinThumb.ClassListContains(MinMaxSlider.movableUssClassName));
            Assert.False(slider.dragMaxThumb.ClassListContains(MinMaxSlider.movableUssClassName));
            slider.Focus();
            Assert.True(slider.dragMinThumb.ClassListContains(MinMaxSlider.movableUssClassName));
            slider.Blur();
            Assert.False(slider.dragMinThumb.ClassListContains(MinMaxSlider.movableUssClassName));

            var uxmlRoot = Clone("<ui:MinMaxSlider name=\"m\" min-value=\"3\" low-limit=\"0\" high-limit=\"10\" />");
            var uxmlSlider = Assert.IsType<MinMaxSlider>(uxmlRoot[0]);
            Assert.Equal(new Vector2(0, 3), uxmlSlider.value);
        }

        // [doc] The Manual's UXML example: <MinMaxSlider label=... min-value="0" max-value="20"
        // low-limit="-10" high-limit="40" />, read by the existing UXML path.
        // Red on 9dbe3085: the stub properties ignore the attributes (lowLimit answers 0).
        [Fact]
        public void UxmlCreatesMinMaxSlider()
        {
            var root = Clone("<ui:MinMaxSlider label=\"UXML Field\" name=\"the-uxml-field\" min-value=\"0\" max-value=\"20\" low-limit=\"-10\" high-limit=\"40\" />");
            var slider = Assert.IsType<MinMaxSlider>(root[0]);
            Assert.Equal("UXML Field", slider.label);
            Assert.Equal(-10f, slider.lowLimit);
            Assert.Equal(40f, slider.highLimit);
            Assert.Equal(new Vector2(0, 20), slider.value);
        }
    }
}

namespace UitkEnumFieldProbes
{
    public enum TypedProbeChoice
    {
        First,
        Second,
        Third,
    }

    /// <summary>An EnumField subclass whose constructor gives the field its type and value.</summary>
    [UxmlElement]
    public partial class TypedProbeEnumField : EnumField
    {
        public TypedProbeEnumField() : base("Typed", TypedProbeChoice.Second) { }
    }
}
