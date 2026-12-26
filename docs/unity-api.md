# Supported UnityEngine API

`Disunity.Engine` implements a subset of the `UnityEngine` API.
This page lists the types and members the assembly defines, grouped the way a game uses them, and says what each one does.
A member described as stored or defined keeps its value and has no effect on the simulation or on a frame.
A member that cannot work throws an exception, and the row names it: usually `NotSupportedException` with the member's name in the message, or `DisunityException` when the native world rejects a value.
A type or member this page does not list is not covered here; read its source before relying on it.

The source of truth is `csharp/Disunity`.
Each type lives in a file of the same name, so `csharp/Disunity/Physics2D.cs` holds `Rigidbody2D` and the 2D colliders.
Writing scripts and hosting them is covered in [Writing C# scripts](csharp-games.md).

## Objects, components and lifecycle

These cover creating, finding and destroying things, which nearly every script uses.

- `Object`: `Instantiate` (original; with parent; with parent and `worldPositionStays`; with position and rotation; with position, rotation and parent; with `InstantiateParameters`; with position, rotation and `InstantiateParameters`), `InstantiateAsync` (see [Assets](#assets-web-requests-json-and-command-buffers)), `Destroy(obj)` for game objects, components, `ScriptableObject`s and managed assets, `Destroy(obj, delay)` for game objects, `DestroyImmediate` for managed assets, game objects and components, `DontDestroyOnLoad`, `name`, `GetInstanceID`, `GetEntityId`, `FindObjectOfType`, `FindObjectsOfType`, `FindFirstObjectByType`, `FindAnyObjectByType`, `FindObjectsByType`, Unity-style null and equality checks on destroyed objects.
  `hideFlags` is stored and `MarkDirty` does nothing, since there is no editor.
  Searches find the active scene objects (game objects and components, or `Object` itself).
  A search for any other type, a search that includes inactive objects, and the obsolete `FindObjectsOfTypeAll` and `FindObjectsOfTypeIncludingAssets` throw `NotSupportedException`.
  These also throw `NotSupportedException`: `Destroy(obj, delay)` on a component or an asset, `DestroyImmediate` on a `ScriptableObject`, `Instantiate` with `worldPositionStays` true under a parent, `Instantiate` with `InstantiateParameters` in world space under a parent or with a valid `scene`, `Instantiate(Object, Scene)`, and `Instantiate` of an asset whose class cannot copy itself.
  `DontDestroyOnLoad` on a non-root object logs a warning and does nothing.
- `GameObject`: `GameObject()`, `GameObject(name)` and `GameObject(name, params Type[])`, `name`, `tag`, `layer` (0 to 31, otherwise `ArgumentException`), `isStatic` (stored), `scene`, `sceneCullingMask`, `CompareTag`, `activeSelf`, `activeInHierarchy`, `SetActive`, `transform`, `gameObject`, `Destroy`, `Dispose`, `Find` (a name, or a path of names separated by `/`), `FindWithTag`, `FindGameObjectWithTag`, `FindGameObjectsWithTag`, `AddComponent<T>` and `AddComponent(Type)`, `GetComponent`, `TryGetComponent`, `GetComponents`, `GetComponentInChildren`, `GetComponentsInChildren`, `GetComponentInParent`, `GetComponentsInParent` (generic, `Type` and `List<T>` forms), `SendMessage`.
  Child searches always check the caller, even when it or its parent is inactive. By default they skip each descendant whose `activeSelf` is false and everything below it. Parent searches skip objects whose chain to the root includes an inactive object. Pass `includeInactive: true` to search every object in either direction.
  `SendMessage` calls the named method, public or not, on each `MonoBehaviour` of an active object; with `RequireReceiver` and no receiver it logs an error, and an exception a receiver throws is logged.
  Most members of a destroyed game object throw `ObjectDisposedException`.
  `CreatePrimitive(type)` makes an object named after the type with a `MeshFilter` naming the shared mesh of that shape and a `MeshRenderer` with no material (the engine has no default material); it gets no collider, because 3D colliders cannot be attached yet.
  A type outside `PrimitiveType` throws `ArgumentOutOfRangeException`.
  `AddComponent` works for scripts and for `Camera`, `Light`, `Light2D`, `UniversalAdditionalCameraData`, `SpriteRenderer`, `Tilemap`, `TilemapCollider2D`, `Canvas`, `RectTransform`, `CanvasGroup`, `Rigidbody2D`, `BoxCollider2D`, `CircleCollider2D`, `AudioListener`, `GUILayer`, `FlareLayer`, `Animator` and `SortingGroup`.
  It throws `NotSupportedException` for `AudioSource`, the 3D physics components and any other type, such as `UnityEngine.UI.Text` (a host creates text with `DisunityHost.CreateText`).
  `AddComponent` honours `[RequireComponent]`, read on the type and its base types, the most derived type first: before it creates the component it adds each required type the object has no component assignable to, recursively, so a derived requirement satisfies a base requirement naming a type it derives from, a required type's own requirements come first and the script's `Awake` sees the components it requires.
  A requirement on `Transform` adds nothing, and a requirement on `RectTransform` turns the object's plain transform into a `RectTransform` that keeps the parent, children, sibling index and local pose.
  A required type that is abstract or an interface with no matching component cannot be added, so the engine logs an error naming both types and adds the requesting component anyway (the engine's choice).
  Requirements that name each other add each type once.
  An attribute that names a type the engine lacks cannot be read (the runtime throws `TypeLoadException`, `FileNotFoundException` or another loader error): the engine reads each type level separately, logs one error naming the requesting type, the level and the cause, skips that level's requirements and still adds the other levels' requirements and the component (the engine's choice).
  A required native type the engine cannot create throws `NotSupportedException` as `AddComponent` of that type does.
  Scene and prefab loading build the components their plans list and do not add required ones.
  Refusing to destroy a component another one requires is not done.
- `Component`: `gameObject`, `transform`, `name` (the game object's name), `tag`, `CompareTag`, `GetComponent`, `TryGetComponent`, `GetComponents`, `GetComponentInChildren`, `GetComponentsInChildren`, `GetComponentInParent` and `GetComponentsInParent`, with the same forms and results as on `GameObject`
- `Behaviour`: `enabled` (not virtual, so a subclass's `base.enabled` reaches the component's own state), `isActiveAndEnabled`.
  The native behaviours (`Camera`, `Canvas`, `CanvasGroup`, `Collider2D`, `Light`, `Tilemap`, `AudioListener` and the other camera layers) derive from it and keep their enabled state natively, so a compiled game that sets `enabled` through `Behaviour` reaches that state.
- `MonoBehaviour`: Messages `Awake`, `OnEnable`, `Start` (also as a coroutine), `FixedUpdate`, `Update`, `LateUpdate`, `OnDisable`, `OnDestroy`, `OnCollisionEnter2D`/`Stay2D`/`Exit2D` (with a `Collision2D`), `OnTriggerEnter2D`/`Stay2D`/`Exit2D` (with a `Collider2D`); `FixedUpdate`, `Update` and `LateUpdate` are called only on scripts whose type defines them with no parameters, public or not, declared on the type or a base type below `MonoBehaviour`, so a script without one costs nothing for it; `StartCoroutine` (on a script that is inactive or being torn down it logs an error and returns null, and the iterator never runs), `StopCoroutine` (given the `Coroutine`, or the `IEnumerator` the coroutine was started from: it stops each running coroutine of that script started from that object, does nothing when none is running, and throws `ArgumentNullException` for null; there is no string form), `StopAllCoroutines`; `useGUILayout` is stored.
  An exception a message throws is logged against the script.
  `OnRectTransformDimensionsChange` (no parameters, found as the per-frame messages are) is sent to a script when the size of its `RectTransform` changes, whether the change comes from its own values, an ancestor, the canvas scale or the screen, and once for the size first laid out. Changes that restore the previous size before a canvas flush produce no message.
  The scripts of an instantiated object are told like those added with `AddComponent`, including when the clone is parented under an object that later resizes.
  The engine does not send it at the write: when something that can move a size has been written (a rectangle's own values, a canvas, the viewport, a reparent, an object's activity, an instantiate), it compares each such script's size with the one it was last told at the start and at the end of the frame's canvas update, and sends the message when they differ.
  A change that is undone before the comparison sends nothing, and a change made by a handler is sent at the next comparison.
  `OnTransformChildrenChanged` and `OnTransformParentChanged` (no parameters, found the same way) are sent when a script changes the hierarchy, at the change itself.
  `Transform.SetParent` to a different parent tells the parent the object leaves and the parent it joins that their children changed, and tells the moved object and every object below it that their parent changed; `Instantiate` under a parent tells that parent.
  `OnTransformParentChanged` reaches enabled scripts even on inactive objects, after the lifecycle messages for the move.
  `OnTransformChildrenChanged` reaches only enabled scripts on active objects. Destroying a child sends it to the parent once, when the child leaves: at once for `DestroyImmediate`, at the frame's cleanup for `Destroy` (to the parent the child had when `Destroy` was called). A parent destroyed in the same frame hears nothing, and `Destroy` with a delay is not announced yet.
  `OnCanvasGroupChanged` (no parameters) is sent to the scripts on a `CanvasGroup`'s object and every object below it when the group's state changes: a setting written to a different value, the group enabled, disabled, added or destroyed (at once, whether the group is retired at the end of the frame or immediately), or a `SetParent` that changes the set of enabled groups above the moved object.
  `OnCanvasHierarchyChanged` (no parameters) is sent to the scripts on an object and every object below it when the nearest enabled `Canvas` above it, the object itself included, changes: a `SetParent` into or out of a different canvas, or a `Canvas` added, destroyed, enabled or disabled on the object or an ancestor. A reparent within one canvas sends nothing.
  Both reach only enabled scripts on active objects, follow `OnTransformParentChanged` on a reparent, and report a handler's exception against its script while the other scripts are still told.
  For rectangle dimension messages, a script that is disabled, on an inactive object or destroyed with `Destroy(script)` earlier in the frame is told nothing and keeps the size it was last told, so it hears of the change once it is enabled and active again; `OnRenderObject` uses the same eligibility rule.
  A script on an object destroyed with `Destroy(gameObject)` is still told until the frame ends, because the managed side learns of that destruction only when the native world retires the object.
  An exception a handler throws is reported against its script and the other scripts are still told; a native error faults the world and fails the step, as for every message.
  No other message is sent (`OnGUI`, `OnApplicationQuit`, `OnMouseDown`, `OnBecameVisible`, `OnValidate` and the 3D collision and trigger messages never run), and `Invoke`, `InvokeRepeating` and `CancelInvoke` are not defined.
- `Transform`: `position`, `rotation`, `localPosition`, `localRotation`, `localScale`, `lossyScale`, `eulerAngles`, `localEulerAngles`, `right`, `up`, `forward`, `localToWorldMatrix`, `worldToLocalMatrix`, `parent`, `root`, `childCount`, `GetChild` (an index out of range throws `ArgumentOutOfRangeException`), enumeration of the children, `GetSiblingIndex`, `SetSiblingIndex`, `SetAsFirstSibling`, `SetAsLastSibling`, `DetachChildren`, `Find`, `IsChildOf`, `SetParent(parent)` and `SetParent(parent, worldPositionStays)` (under a parent whose scale makes its matrix singular the world pose cannot be kept, so the child keeps its local values as with `worldPositionStays` false; the engine's choice), `hasChanged`, `TransformPoint`, `InverseTransformPoint`, `TransformDirection`, `InverseTransformDirection`, `TransformVector`, `InverseTransformVector`, `Translate`, `Rotate`, `RotateAround`, `LookAt`, `SetPositionAndRotation`, `GetPositionAndRotation` and the local forms of the last two.
  `hasChanged` is set by scripts only; moves made by physics do not set it.
- `ScriptableObject`: `name`, `CreateInstance<T>`, `CreateInstance(Type)` and `CreateInstance(string)`, with `Awake`, `OnEnable`, `OnDisable` and `OnDestroy`.
  An abstract or generic type throws `ArgumentException`; a class name that matches no type, or several, throws `InvalidOperationException`.
- Attributes: The attribute classes the shipped games and their bundled assemblies reference: `SerializeField`, `SerializeReference`, `Header`, `Range`, `CreateAssetMenu`, `RuntimeInitializeOnLoadMethod`, and in `UnityEngine` `PropertyAttribute` (the base of `Header`, `Range`, `Space`, `Tooltip` and `ColorUsage`), `Space`, `Tooltip`, `ColorUsage`, `Delayed`, `TextArea`, `HelpURL`, `ExcludeFromPreset`, `SelectionBase`, `RequireComponent`, `AddComponentMenu`, `ContextMenu`, `DefaultExecutionOrder`, `DisallowMultipleComponent`, `ExecuteAlways`, `ExecuteInEditMode`, `HideInInspector` and the three `ImageEffect` markers (`ImageEffectOpaque`, `ImageEffectAllowedInSceneView`, `ImageEffectTransformsToLDR`), `UnityEngine.Rendering` (`ResourcePath`, `ResourcePaths`, `ResourceFormattedPaths`, `RecreatePipelineOnChange`, and `SupportedOnRenderPipeline` with `IsTypeSupportedOnRenderPipeline(type, pipeline)`, which is true for a type without the attribute and otherwise when the pipeline is a named type or derives from one, the engine's choice), `UnityEngine.Scripting` (`Preserve`, `AlwaysLinkAssembly`), `UnityEngine.Scripting.APIUpdating` (`MovedFrom`) and `UnityEngine.Serialization` (`FormerlySerializedAs`).
  An attribute that none of those assemblies references is not declared; the list follows an inventory of their references and the runtime errors of the Linux player.
  They hold their declared data so that scripts compile.
  The engine reads only `RequireComponent` in a running game, when `AddComponent` is called (see `GameObject`): `Range` limits nothing and `DefaultExecutionOrder` changes no order.
  A scene load binds public and `[SerializeField]` fields (see Loading scenes).
  `RuntimeInitializeOnLoadMethod` methods run when the host calls `RuntimeHooks` with the hooks listed in the player's manifest; the attribute defaults to `AfterSceneLoad`, and `RuntimeInitializeLoadType` carries the numbers that manifest stores (`AfterSceneLoad` 0, `BeforeSceneLoad` 1, `AfterAssembliesLoaded` 2, `BeforeSplashScreen` 3, `SubsystemRegistration` 4).

Instantiated objects have their internal references remapped to the clone, as in Unity, and their `Awake` and `OnEnable` run before `Instantiate` returns.
The clone's root is named after the original with a `(Clone)` suffix.
Prefab assets are templates that take part in nothing until instantiated.
`Destroy` follows Unity's timing: the object stops receiving update messages at once, but searches still find it and it compares non-null until the end of the frame, when `OnDisable` and `OnDestroy` run.
`Destroy(component)` has the same timing for a script or native component: searches still find it and it compares non-null until the end of the frame, and a script's `OnDisable` and `OnDestroy` run in that frame's cleanup; destroying it twice does nothing.
A component destroyed and replaced in one call leaves only the replacement.
Destroying a `Transform` or `RectTransform` logs an error and changes nothing (the engine's choice; destroy the game object).
`DestroyImmediate` on a component or game object takes effect for queries at once: the target (and a game object's descendants) drop out of `GetComponent`, `GetComponentsInChildren`, `FindObjectsByType`, `childCount` and `GetChild` and compare equal to null, and the queued `OnDisable` and `OnDestroy` messages run before it returns, including when called inside a message (the engine's choice; the same cleanup also runs the messages of anything else already destroyed in the frame).
Native storage is still retired at the end of the frame.

## Loading scenes

A host loads a Unity scene from the plan `unity-import plan` writes, with `DisunityHost.LoadScene(planJson, new SceneLoadOptions(gameAssembly, fontBytes))`.
The game's scripts are compiled into `gameAssembly` unchanged; `csharp/OriginalGames` shows a project that does this for a game checkout.
`fontBytes` returns the TrueType bytes for a package font by name, such as Unity's `Arial`.
The loader builds every object, engine component and script, sets serialized fields, registers the project's input axes, and then runs `Awake` and `OnEnable` for the scene together, as a Unity scene load does.
Prefabs the scene references are kept as templates for `Instantiate` until the returned `LoadedScene` is disposed.
If anything fails, the world is left as it was and `SceneLoadException` names the object, component or field.

Serialized fields bind as Unity deserializes them.
Public and `[SerializeField]` fields are set; static, readonly and `[NonSerialized]` fields are not.
A field the scene does not mention keeps its initializer, and scene data for a field the script no longer declares is ignored.
Supported field types are numbers, `bool`, enums, `string`, `Vector2`, `Vector3`, `Vector4`, `Vector2Int`, `Vector3Int`, `Quaternion`, `Color`, `Color32`, `Rect`, `RectInt`, `Bounds`, `BoundsInt`, `Matrix4x4`, `LayerMask`, `RenderingLayerMask`, `AnimationCurve`, `Gradient`, references to objects, components, sprites, fonts and `ScriptableObject` assets, `UnityEvent` and `UnityEvent<T>` with up to four arguments, `[Serializable]` classes, arrays and `List<T>`.
A `[SerializeReference]` field or list element holds the class the plan names (`{"$managed": {"class", "assembly", "fields"}}`), found in the named assembly, which must fit the declared type, be a non-abstract class and not be a `UnityEngine.Object`; a null reference loads as null. A prefab's references to another resource prefab resolve to its template root or, for a component-typed field, the matching component on that root. Instantiating the owner keeps those external asset references and remaps references into the owner's own hierarchy.
Any other type fails the load.
A `[Serializable]` class that derives from a collection, such as a `Dictionary` subclass with serialized key and value lists, loads and is copied through its own serialized fields, as the engine's serializer treats it; a collection type with no serialized fields of its own, such as a bare `Dictionary` or `HashSet<T>`, fails the load.
Every deserialized object, nested ones included, has `OnAfterDeserialize` called once its fields are set, innermost first, and `Object.Instantiate` calls `OnBeforeSerialize` on each nested source value and `OnAfterDeserialize` on its copy.
A `[Serializable]` class with no parameterless constructor, public or not, is created without running any constructor, so its state is exactly its serialized data, and a field the data omits holds the type's default; a class with a parameterless constructor runs it and keeps its field initializers.
`Object.Instantiate` copies serializable fields the same way.
When a field cannot be read, the load error names the field and the innermost exception's type and message.

`LoadedScene.UnregisteredAxes` lists input axes that need a joystick or name a button the engine does not know; reading one fails as an unregistered axis does.
`LoadedScene.Differences` lists authored content the engine does not reproduce, such as UI event components, which are not built.
`LoadedScene.Textures` gives the identity each scene texture's sprites use, for the host to upload.

## Time, input and coroutines

- `Time`: `deltaTime`, `fixedDeltaTime` (read only), `time`, `frameCount`, `renderedFrameCount`, `unscaledDeltaTime`, `unscaledTime`, `smoothDeltaTime`, `timeScale` (0 to 100; a value outside the range is clamped with a warning and NaN throws `ArgumentOutOfRangeException`), `maximumDeltaTime` (a non-finite value throws `ArgumentOutOfRangeException`), `realtimeSinceStartup`, `realtimeSinceStartupAsDouble`.
  The native world owns the clock, so every value includes the time scale and the maximum frame length.
- `Input`: `GetKey`, `GetKeyDown`, `GetKeyUp`; `GetAxis` (smoothed) and `GetAxisRaw` for any axis the host registered; `GetButton`, `GetButtonDown` and `GetButtonUp`, which read the keys of a registered axis; `anyKey`, `anyKeyDown`.
  The desktop mouse is present. `mousePosition`, buttons 0 through 2, and `mouseScrollDelta` read the native input projection for the current fixed or dynamic callback phase. Position is expressed in managed `Screen` pixels with bottom-left origin; the retained window maps top-left physical client pixels into that viewport and flips Y once. Wheel values use legacy line units; native pixel wheel deltas convert at 120 pixels per line. The host reports no touch input.
  There are no touches: `touchSupported` is false, `touchCount` is 0, `touches` is empty and `GetTouch` throws `ArgumentOutOfRangeException`.
  `compositionString` is empty, and `imeCompositionMode` and `compositionCursorPos` are stored.
  `Touch` is a data struct.
- `KeyCode`: Keyboard, mouse and joystick members with the standard numeric values (`Backspace` 8, `Return` 13, `Escape` 27, `Space` 32, `Alpha0` to `Alpha9` 48 to 57, `A` to `Z` 97 to 122, `Delete` 127, `Keypad0` 256, `UpArrow` 273, `F1` to `F15` 282 to 296, `LeftShift` 304, `Mouse0` 323, `JoystickButton0` 330, `Joystick1Button0` 350 through `Joystick8Button19` 509), the punctuation members, and the aliases `RightApple` and `LeftApple` for the Command keys.
  A game's compiled key constants and `Enum.Parse<KeyCode>` of a key name read the member they name.
  The desktop host delivers letters, digits, `F1` to `F12`, the arrows, editing keys, modifiers and punctuation; it reports a modifier without its side, so `Shift`, `Control` and `Alt` press the left key (the engine's choice).
  Keypad, mouse and joystick buttons are never pressed, and `anyKey` scans only the keys the host delivers.
- `UnityEngine.InputSystem.Keyboard`: `Keyboard.current.aKey` and `dKey` with `isPressed`
- Yield instructions: `WaitForSeconds`, `WaitForSecondsRealtime`, `WaitForFixedUpdate`, `WaitForEndOfFrame`, `null` (next frame), nested `IEnumerator`, a `CustomYieldInstruction` subclass (checked once a frame), an `AsyncOperation` (the coroutine resumes in the first frame after it is done).
  Yielding anything else, including a `Coroutine`, throws `NotSupportedException`.

No axes exist until the host registers them with `DisunityHost.RegisterInputAxis`, giving each a name, negative and positive keys, alternate keys, gravity, sensitivity, dead zone, snap and invert, as in Unity's Input Manager.
Asking for an unregistered axis throws `ArgumentException`.
A scene plan or a player's resource plan registers its axes at load: a mouse movement axis such as `Mouse X` registers with no keys and reads 0, because the engine's mouse never moves, while a joystick axis, or a key axis that names a button the engine does not know (a misspelling, `joystick 9 button 0`), stays unregistered and is logged.
A button name registers for every key the engine defines: `backspace`, `tab`, `return`, `enter` (the keypad Enter), `escape`, `space`, `delete`, `insert`, `home`, `end`, `page up`, `page down`, `up`, `down`, `left`, `right`, `left shift`, `right shift`, `left ctrl`, `right ctrl`, `left alt`, `right alt`, `left cmd`, `right cmd`, `f1` to `f15`, `0` to `9`, `a` to `z`, the keypad `[0]` to `[9]`, `[+]`, `[-]`, `[*]`, `[/]`, `[.]` and `[=]`, `equals`, the punctuation marks, `mouse 0` to `mouse 6`, `joystick button 0` to `joystick button 19` and `joystick K button N` for K 1 to 8.
A button the machine may have but nothing here presses (a mouse or joystick button, since no joystick is attached) registers and reads never pressed, as mouse movement reads zero (the engine's choice).
A player takes its axes from the `InputManager` of `globalgamemanagers`; the Old World player lists 20, among them `Horizontal`, `Vertical`, `Mouse X`, `Mouse Y`, `Mouse ScrollWheel`, `Submit` and `Cancel`.
Gamepads and Input System actions are not implemented, and the mouse and touch members are idle as the `Input` row describes.
A coroutine that yields `WaitForEndOfFrame` resumes once, after every `LateUpdate` of the frame; one that yields it while resuming from that point waits for the end of the next frame.

## Player settings and scenes

- `QualitySettings`: `antiAliasing`, `globalTextureMipmapLimit`, `maximumLODLevel`, `maxQueuedFrames`, `vSyncCount`, `lodBias`, `enableLODCrossFade`, `billboardsFaceCameraPosition` (stored only, on by default), `shadowDistance`, `shadows`, `shadowmaskMode` (stored only, distance shadowmask by default, because the engine bakes no lighting), `activeColorSpace`, `names`, `GetQualityLevel` and `SetQualityLevel`.
  The state is the engine's own and resets when a world loads: one level named "Default", anti-aliasing 0, vertical sync 1, LOD bias 1, LOD cross-fade on, billboards facing the camera position, shadow distance 150, gamma.
  A player's start sets `activeColorSpace` to the project's `m_ActiveColorSpace` (read from `PlayerSettings` of Unity 6000.3 players; Old World is linear) through `DisunityHost.SetColorSpace`, once before the game's scripts run, and the default render formats follow it: the sRGB variants in linear, the plain variants in gamma.
  Before the host sets a color space, `activeColorSpace` reports gamma while the default render formats assume linear, as URP projects use (the engine's choice); a player of another Unity release has no color space in its plan and stays in that state.
  In a linear color space, `Material.SetColor` keeps the exact color a game set for `GetColor` and writes its shader-space value to the material's vector slot (RGB converted to linear, alpha unchanged, unless that shader declares the property with `ShaderPropertyFlags.HDR`, in which case it passes through). Changing a material's shader recalculates that vector from the saved color. `SetVector` removes the saved-color interpretation and is never converted; a vector property also remains unchanged across shader changes. `Material.SetColorArray` and `MaterialPropertyBlock.SetColor` and `AddColor` always convert to linear, and the matching getter converts back. `Shader.SetGlobalColor` and `CommandBuffer.SetGlobalColor` preserve the color exactly as supplied; `GetGlobalColor` and `GetGlobalVector` return those same values. Gamma space converts nothing. A material or block color is converted when it is set, so a project's color space is set before its scripts run. The play host fills a color property a material leaves unset from the shader's declared default, and in a linear project it converts that default (RGB only) unless the shader declaration carries flag `0x10`; a declared vector default is never converted. The host takes the color space from the same `project` setting the request gives the managed side.
  The play request's `project` object can also carry `lights_use_linear_intensity` and `lights_use_color_temperature`, which the start copies to `GraphicsSettings.lightsUseLinearIntensity` and `lightsUseColorTemperature`; the importer does not write them yet, because the stripped `GraphicsSettings` layout does not show where they are stored, so both stay off.
  The engine does not know a project's per-level values yet, so switching levels changes only the current index.
  `SetQualityLevel` with an index at or above the level count selects the last level (the original Old World player calls it with 3 and defines three levels, and runs on); a negative index throws `ArgumentOutOfRangeException`.
  The setters also throw `ArgumentOutOfRangeException` for `antiAliasing` other than 0, 2, 4 or 8, a negative `globalTextureMipmapLimit` or `maximumLODLevel`, `maxQueuedFrames` outside 1 to 10, `vSyncCount` outside 0 to 4, a `lodBias` that is not finite and positive, a negative or NaN `shadowDistance`, and an undefined `shadows`.
  Each level can hold a render pipeline asset: `GetRenderPipelineAssetAt(index)` reads one (an index outside the levels throws `ArgumentOutOfRangeException`) and `renderPipeline` reads and replaces the current level's.
  Levels start without assets, and a loading world clears them.
  Hosts supply levels and color space with `DisunityHost.SetQualityLevels` and `SetColorSpace`; a player's start gives each level its asset with `DisunityHost.ApplyRenderPipelines`.
- `SceneManager`: `GetActiveScene`, `SetActiveScene`, `sceneCount`, `GetSceneAt`, `sceneCountInBuildSettings`, the `sceneLoaded`, `sceneUnloaded` and `activeSceneChanged` events, and `LoadScene` and `LoadSceneAsync` by name or build index, in `Single` or `Additive` mode.
  A scene is found by its name (the file name without `.unity`), its path, or its path without `Assets/` and `.unity`.
  A player's build is the scene list in the play request; a project run has one scene, its plan, and loading any other throws `ArgumentException` naming it.
  A load takes effect in the delayed-tasks phase of the frame that is running or next runs (the engine's choice).
  A `Single` load raises `sceneUnloaded` for each loaded scene and destroys its roots through `Destroy` except those marked `DontDestroyOnLoad` (so `OnDisable` and `OnDestroy` run), the new plan loads and its scripts wake, then `sceneLoaded` and `activeSceneChanged` are raised.
  An `Additive` load adds the scene beside the loaded ones and raises only `sceneLoaded`; the active scene stays.
  `sceneCount` and `GetSceneAt` list the loaded scenes in load order.
  `SetActiveScene` makes a loaded scene active and raises `activeSceneChanged` when it changes.
  Objects created at run time join the active scene; an additive scene owns the roots its load created.
  `sceneLoaded` is raised once the scene's objects have received `Awake` and `OnEnable`, before any `Start`; during `Awake` the old scene is still the active scene.
  A scene whose plan failed to build throws `InvalidOperationException` naming the scene and the planning error.
  An undefined `LoadSceneMode` throws `ArgumentOutOfRangeException`.
  There is no `UnloadSceneAsync`.
  A scene script whose class cannot load, because it uses an engine type the engine does not define, is left off its object like a missing script: the scene still loads, a warning is logged and the plan's differences name it.
  Any other failure while a scene loads throws `SceneLoadException` naming the object and component, the exception and each inner exception.
- `SceneUtility`: `GetScenePathByBuildIndex` (empty for an index outside the build) and `GetBuildIndexByScenePath` (-1 for a path outside the build).
- `Scene`: `name`, `path`, `buildIndex`, `handle` (a `SceneHandle`), `isLoaded`, `IsValid`, `rootCount` and `GetRootGameObjects`.
  Each load gets a new handle.
  Roots marked `DontDestroyOnLoad` and their children belong to no scene (`GameObject.scene` is the invalid scene), where the engine's choice differs from a separate "DontDestroyOnLoad" scene.
- `SceneHandle`: The value `Scene.handle` returns: a struct over the engine's scene id with `==`, `!=`, `Equals`, `GetHashCode`, `CompareTo` (by raw value), `ToString` (the raw value), `GetRawData`, `FromRawData` and implicit conversions to and from `int` (the scene id; the default handle is 0).
  The default handle is the invalid scene's.
  The raw value is the scene id as an unsigned number (the engine's choice).
- `RectOffset`: `left`, `right`, `top`, `bottom`, `horizontal`, `vertical`, `Add` (grows a `Rect` outwards), `Remove` (shrinks it inwards) and `ToString`.
  Values may be negative.
- `SecondarySpriteTexture`: `name` and `texture`.
  `Sprite.GetSecondaryTextureCount` returns 0 and `Sprite.GetSecondaryTextures` copies none, since sprites the engine builds carry no secondary textures.
- `UISystemProfilerApi`: `BeginSample`, `EndSample` and `AddMarker`, and `SampleType`.
  The engine has no profiler capture, so markers are accepted and dropped.
- `TouchScreenKeyboard`, `RangeInt`: The type exists so UI scripts load.
  The engine has no on-screen keyboard: `isSupported`, `isInPlaceEditingAllowed` and `visible` are false, `area` is empty and `hideInput` is stored.
  Every `Open` overload throws `NotSupportedException` (the engine's choice, since callers check `isSupported`), so no instance exists and the instance members (`text`, `active`, `status`, `characterLimit`, `canGetSelection`, `canSetSelection`, `selection`, `type`, `targetDisplay`) throw `NotSupportedException`.
  `TouchScreenKeyboard.Status` is `Visible`, `Done`, `Canceled` and `LostFocus`.
  `RangeInt` holds `start`, `length` and `end`.
- `Canvas.GetDefaultCanvasMaterial`, `Canvas.GetETC1SupportedCanvasMaterial`: Static.
  Return one shared `Material` named "Default UI Material" on the shader `UI/Default`, which the engine registers with render queue 3000 (transparent) and one pass (the engine's choice).
  The material is created on first use; if a game destroys it the next call makes a new one.
  The ETC1 form returns the same material, since the engine has no split colour and alpha textures.
  A graphic on this material, or on any material whose shader has no source, draws with the engine's own UI look; the material's properties are not read.
- `UnityEngine.Sprites.DataUtility`: Static.
  `GetOuterUV` is the sprite's `textureRect` divided by its texture size and `GetInnerUV` is that rectangle inset by the border (where the sprite's rectangle has padding around its pixels, the padding counts toward the border), both as (xMin, yMin, xMax, yMax).
  For an unrotated packed sprite, these UVs reference the packed atlas rectangle with V measured from the bottom row.
  `GetPadding` is the offset of the pixels inside `rect` as (left, bottom, right, top), zero for a tight sprite.
  `GetMinSize` is (left + right, bottom + top) of the border.
  A sprite with no managed texture, such as a sprite of the scene, gets the unit UV (0, 0, 1, 1) for both UVs and zero padding (the engine's choice).
  A null sprite throws `ArgumentNullException`.
- `Event`: The immediate-mode GUI event record: `type`, `rawType`, `mousePosition`, `delta`, `button`, `clickCount`, `modifiers` (with `shift`, `control`, `alt`, `command`, `capsLock`, `numeric` and `functionKey`), `pressure`, `keyCode`, `character`, `commandName`, `displayIndex`, `isKey`, `isMouse`, `isScrollWheel`, `Use`, `GetTypeForControl`, the copy constructor, `Equals` and `ToString`.
  The engine draws no OnGUI layer, so `Event.current` is null. With a world loaded, `PopEvent` and `GetEventCount` expose this frame's key-down events, committed text characters, and key-up events; each frame's queue is built on first use and discarded when the frame advances. Key events carry held Shift, Control, Alt and Command modifiers. `PopEvent` copies the next event and leaves its argument untouched when the queue is empty; `GetEventCount` counts events still waiting to be popped. With no world loaded, there are no events.
  After `Use`, `type` reads `Used` and `rawType` keeps the earlier type (the engine's choice); setting `type` clears the use.
  `Event.KeyboardEvent` throws `NotSupportedException`.
  `keyCode` is the engine's `KeyCode`.
- `MissingComponentException`: The exception type, with the usual constructors.
- `ICanvasRaycastFilter`: The interface, so UI scripts that implement it load.
  The engine sends no UI pointer events yet, so nothing calls it.
- `AsyncOperation`: `isDone`, `progress`, `priority`, `allowSceneActivation` and `completed`.
  A `LoadSceneAsync` operation has progress 0 until the load happens and 1 after it.
  With `allowSceneActivation` false it reports 0.9 and waits; setting it true loads at the next frame's delayed-tasks phase.
  A coroutine that yields the operation resumes in the first frame after it is done; the native scheduler owns that resumption.
  `ResourceRequest` (from `Resources.LoadAsync`) and `AsyncInstantiateOperation` derive from it.
- `Cursor`: `visible`, `lockState` and `SetCursor`.
  `SetCursor` stores the texture, hotspot and mode, and a null texture restores the default cursor; the engine draws no cursor image.
  The play window does not apply the state yet; a presentation host reads `DisunityHost.CursorVisible`, `CursorLockState`, `CursorTexture`, `CursorHotspot` and `CursorMode`.
- `UIElements.PanelInputConfiguration`: A `MonoBehaviour` with `settings` (`PanelInputConfiguration.Settings`, data fields with `Settings.Default`: `AutoSwitch` redirection, world space input on, every layer, unlimited distance, panel components created automatically) and `PanelInputRedirection`.
  A world has no UI Toolkit panels, so the static `current` is null and an event system drives uGUI only.
  An undefined redirection throws `ArgumentOutOfRangeException`.
- `UIElements.IPointerEvent`, `UIElements.IRuntimePanelComponent`, `UIElements.PointerEventBase<T>`: Public interfaces with no members, and an abstract generic class implementing `IPointerEvent` with none, so packages that mention them load.
  A world has no UI Toolkit panels and raises no pointer events.
  Members are added as a player's runtime errors ask for them.
- `Screen`: `width`, `height`, `dpi`, `currentResolution`, `resolutions`, `mainWindowDisplayInfo`, `GetDisplayLayout`, `safeArea` (the whole screen), `cutouts` (empty) and `mainWindowPosition` (zero) describe the one display the window fills.
  The host supplies the size, density and refresh rate with `DisunityHost.SetViewport` and `SetScreen`.
  `fullScreen`, `fullScreenMode`, `SetMSAASamples` and `SetResolution` record the request: `SetResolution` keeps the window size and logs a warning once, `SetMSAASamples` accepts 0, 1, 2, 4 and 8 and throws `ArgumentOutOfRangeException` for any other count, and `SetResolution` throws `ArgumentOutOfRangeException` for a width or height of zero or less.
  `orientation` is always `LandscapeLeft` and ignores writes.
  `MoveMainWindowTo` throws `NotSupportedException`.
  `Resolution`, `RefreshRate` and `DisplayInfo` are data structs.
- `Display`: `Display.main` and `Display.displays` hold the one display.
  `renderingWidth`, `renderingHeight`, `systemWidth` and `systemHeight` equal the screen size, `active` is true, `Activate` does nothing, `colorBuffer` and `depthBuffer` are default values, `MultiDisplayLicense` returns false and `RelativeMouseAt` returns its input with a display index of 0.
  `SetParams` and `SetRenderingResolution` throw `NotSupportedException`.
  `onDisplaysUpdated` accepts handlers and never fires.
  `UnityEngineInternal.DisplayInternal.IsASecondaryDisplayIndex` is false for every index, since there is one display.
- `UnityEngine.Identifiers.Identifiers`: `installationId` is a random GUID stored as `installation-id` in `Application.persistentDataPath`.
  Processes using the same path share it.
  Delete that file to reset it.
  The engine does not read hardware identifiers or send the value anywhere; an empty persistent path or a storage error fails instead of creating a per-process replacement.
- `SubsystemManager`: `GetSubsystems`, `GetInstances`, `GetSubsystemDescriptors` and `GetAllSubsystemDescriptors` clear the list they are given and leave it empty, because the engine has no XR device and loads no subsystem runtime.
  A null list throws `ArgumentNullException`.
  `beforeReloadSubsystems`, `afterReloadSubsystems`, `reloadSubsytemsStarted` and `reloadSubsytemsCompleted` (spelled as in the public API) accept handlers and never fire.
- `ISubsystem`, `ISubsystemDescriptor`, `IntegratedSubsystem`, `IntegratedSubsystemDescriptor`: The interfaces and base classes.
  A subsystem is never running, and `Start` and `subsystemDescriptor` throw `NotSupportedException`; `Stop` and `Destroy` do nothing.
  A descriptor has an empty `id`, and `Create` throws `NotSupportedException`.
- `XRDisplaySubsystem`, `XRDisplaySubsystemDescriptor`: The engine has no XR devices, so `SubsystemManager` never returns a display and URP renders without XR.
  An instance can be constructed; `running` is false and every member that would talk to a device (`zNear`, `zFar`, `sRGB`, `textureLayout`, `GetRenderPassCount`, `GetRenderPass`, `GetCullingParameters`, `GetRenderTextureForRenderPass`, `GetMirrorViewBlitDesc`, `AddGraphicsThreadMirrorViewBlit`, `scaleOfAllViewports`, `scaleOfAllRenderTargets`, `displayOpaque`, `contentProtectionEnabled` and the rest) throws `NotSupportedException` naming the member.
  The nested `XRRenderPass`, `XRRenderParameter`, `XRBlitParams` and `XRMirrorViewBlitDesc` are data structs; a render pass reports no render parameters and a blit description holds no blit parameters, so their `Get...` calls throw `ArgumentOutOfRangeException`.
  `TextureLayout`, `ReprojectionMode`, `LateLatchNode` and the `XRMirrorViewBlitMode` constants are defined.
  The descriptor has `disablesLegacyVr` and `enableBackBufferMSAA` false, and `Create` throws.
- `XRSettings`: The engine has no XR devices.
  `enabled` is false and setting it to true throws `NotSupportedException`; `isDeviceActive` is false, `loadedDeviceName` is empty, `supportedDevices` is empty, `eyeTextureWidth` and `eyeTextureHeight` are 0, `eyeTextureDesc` is a default descriptor, `deviceEyeTextureDimension` is `None` and `stereoRenderingMode` is `MultiPass`.
  `eyeTextureResolutionScale`, `renderViewportScale` and `occlusionMaskScale` (all 1), `useOcclusionMesh` and `showDeviceView` (both true) and `gameViewRenderMode` (`BothEyes`) are stored and change nothing.
  `LoadDeviceByName` accepts "" and "None" and throws `NotSupportedException` for any other name.
- `Graphics`: Static values: `activeTier` is `Tier3` and can be set (stored, nothing reads it), `minOpenGLESVersion` is `None`, `preserveFramebufferAlpha` is false, `activeColorGamut` is `sRGB`, and `activeColorBuffer` and `activeDepthBuffer` report the current direct render-buffer binding or the default buffer when none is active.
  `ExecuteCommandBuffer(buffer)` sends the buffer's commands to the world, in the order they were recorded, and leaves the buffer as it was, so executing it again sends them again; a null buffer throws `ArgumentNullException` and a released one `ObjectDisposedException`.
  `Blit` and `CopyTexture` record offscreen work in the world, in call order, and draw nothing themselves: the host executes the list with the world's materials and render textures.
  The destination is a `RenderTexture` (created if needed); the source is a `Texture2D` with pixels, a render texture, or null for a blit.
  `Blit(source, dest, material)` is an overload of its own, because a compiled game binds to it, and records pass -1 (every pass) as the form with a pass does.
  `Blit(source, material, pass)` draws into `RenderTexture.active`.
  A null or destroyed material throws (`ArgumentNullException`, `ArgumentException`), as does a `pass` below -1 or, when the material's shader declares its passes, at or past the pass count, a destroyed source or destination, a mip level a texture lacks and a negative element.
  A blit with a null destination (the screen), with a scale or offset other than one and zero, or with a depth slice other than 0, `BlitMultiTap`, the region form of `CopyTexture`, a copy into a texture that is not a render texture, and a source that is neither a `Texture2D` with pixels nor a render texture throw `NotSupportedException` naming the overload.
  `CopyTexture(src, dst)` records one copy of element 0 per mip level both textures have.
  Every other call that would draw, copy or run GPU work throws `NotSupportedException` naming the member, because the engine draws through render-plan and render-scene: `ConvertTexture`, `CopyBuffer`, `DrawTexture`, `SetRandomWriteTarget`, `ClearRandomWriteTargets`, `ExecuteCommandBufferAsync`, `CreateGraphicsFence`, `CreateAsyncGraphicsFence`, `WaitOnAsyncGraphicsFence`, `DrawMesh` (every form, including the shorter forms a caller compiled against binds to), `DrawMeshNow`, `DrawMeshInstanced`, `DrawMeshInstancedProcedural`, `DrawMeshInstancedIndirect`, `DrawProcedural`, `DrawProceduralNow`, `DrawProceduralIndirect`, `DrawProceduralIndirectNow`, `RenderMesh`, `RenderMeshInstanced`, `RenderMeshIndirect`, `RenderMeshPrimitives`, `RenderPrimitives`, `RenderPrimitivesIndexed`, `RenderPrimitivesIndirect` and `RenderPrimitivesIndexedIndirect`.
  Drawing through them is not supported yet.
  `SetRenderTarget(RenderTexture)` has an overload for each of its one to four arguments (render texture, mip level, cubemap face, depth slice), because a compiled game calls the overload it was built against.
  It sets `RenderTexture.active` to the texture, creating it if needed, and draws nothing; null makes the screen the target again.
  A mip level outside the texture's chain or a depth slice outside its `volumeDepth` throws `ArgumentException`.
  `SetRenderTarget(RenderBuffer colorBuffer, RenderBuffer depthBuffer)` also accepts a mip level, cube face and depth slice. The array overload binds one to eight distinct color surfaces in output order. All surfaces must belong to live render textures of the same size. A separate depth surface can belong to any of them or another texture. The all-zero depth buffer leaves depth unspecified, so Play uses the first color texture's own depth attachment.
  `SetRenderTarget(RenderTargetSetup)` copies the color array and records the same ordered buffers and optional depth with the setup's mip level, cube face and depth slice. A negative mip or slice or an undefined cube face throws `ArgumentOutOfRangeException` before texture creation. Play skips recorded bindings with a missing mip or a face or slice index above zero.
  The setup needs one entry per color in both `colorLoad` and `colorStore`. Only `Load` and `Store` are supported for color and depth. Other actions throw `NotSupportedException` before the binding or command list changes.
  A direct buffer call records one target command in the world. `RenderTexture.active` and `activeColorBuffer` identify the first color, and `activeDepthBuffer` reports the explicit depth or the default buffer. Releasing or destroying any attachment, assigning `RenderTexture.active`, or selecting a whole texture or the screen clears the buffer binding. Releasing a secondary color or separate depth leaves the first texture active. Invalid buffers leave the binding and command list unchanged.
- `ComputeShader`: A planned compute shader (a player's plan lists them like shaders, with `name`, `file`, `path_id` and `kernels`) is built once per reference, so a script field of this type is no longer null.
  `FindKernel` (an `ArgumentException` for a name it lacks), `HasKernel`, `GetKernelThreadGroupSizes` (the size the plan states; for a kernel whose data states none it asks the host to flush, and throws `NotSupportedException` naming the member if nobody has stated one), `SetInt`, `SetBool`, `SetFloat`, `SetVector` and `SetMatrix` (shader-wide, by name or property ID), `SetBuffer`, `SetTexture` and `SetTextureFromGlobal` (per kernel) and `Dispatch`.
  The world holds the values, and `Dispatch` records the kernel, the group counts (1 to 65535 each) and a snapshot of the shader-wide values merged with the kernel's, in call order with the other offscreen work; later changes do not reach an earlier dispatch.
  `SetTextureFromGlobal` names a global texture property; `Dispatch` replaces it in the record by the texture the global shader state holds under that name at the call (an asset, a render texture, or none when it is unset), so a global that scripts change later does not change the record.
  The engine runs no compute work itself: a host that executes it registers a GPU flush handler (`DisunityHost::set_gpu_flush` in `disunity-runtime`, or `disunity_gpu_flush_register` in the ABI).
  A kernel index outside the shader throws `ArgumentOutOfRangeException`.
  `SetFloats`, `EnableKeyword`, `DisableKeyword`, `SetConstantBuffer` and `DispatchIndirect` throw `NotSupportedException` naming the member.
  Values set before a world was unloaded are not carried into the next world.
- `GraphicsFormatUtility`: Converts between `TextureFormat`, `RenderTextureFormat` and `GraphicsFormat` with the engine's format tables (`GetGraphicsFormat`, `GetTextureFormat`, `GetRenderTextureFormat`, `GetSRGBFormat`, `GetLinearFormat`), and reports `IsSRGBFormat`, `IsHalfFormat` (a color format whose channels are all 16-bit floats), `IsIEEE754Format` (a color format of 16 or 32-bit float channels; packed float and depth formats are not), `IsDepthFormat`, `IsStencilFormat`, `IsDepthStencilFormat` (a format with depth bits, stencil or both, the engine's choice for stencil only), `GetDepthBits`, `GetStencilBits`, `GetDepthStencilFormat` (0, 16, 24 or 32 depth bits, and with a second argument 0 or 8 stencil bits; other counts throw `ArgumentException`), `IsCompressedFormat`, and the block size in bytes and block width and height in texels (`GetBlockSize`, `GetBlockWidth`, `GetBlockHeight`; an uncompressed texel is a 1x1 block), and whether a `TextureFormat` is Crunch-compressed (`IsCrunchFormat`).
  `GetColorComponentCount`, `GetAlphaComponentCount`, `GetComponentCount` and `HasAlphaChannel` count the red, green, blue and alpha channels a format's name lists (the shared exponent of `E5B9G9R9` is not a channel; a depth or stencil format has none).
  `GetFormatString` returns the format's name.
  A format outside the tables throws `NotSupportedException` naming it.
  No member draws.
- `HDROutputSettings`: `main` and `displays` (one display) report no HDR output: `available`, `active` and `HDRModeChangeRequested` are false, `displayColorGamut` is `sRGB`, `graphicsFormat` and `format` are `R8G8B8A8_UNorm` and the luminance range is 0.
  `RequestHDRModeChange(false)` finds HDR off already and changes nothing; `RequestHDRModeChange(true)` throws `NotSupportedException` naming the member, because the display cannot enter an HDR mode.
  `automaticHDRTonemapping` (true at first) and `paperWhiteNits` (160 at first) are stored.
- `ScalableBufferManager`: `widthScaleFactor` and `heightScaleFactor` start at 1 and `ResizeBuffers(width, height)` stores them; a factor outside 0 to 1 or NaN throws `ArgumentOutOfRangeException` and leaves both as they were.
  The engine draws no dynamically scaled buffer, so a factor changes nothing else.
- `FrameTiming`, `FrameTimingManager`: `FrameTiming` is plain data.
  The engine measures no frame: `IsFeatureEnabled()` is false, `CaptureFrameTimings()` has no timings to capture, `GetLatestTimings(count, timings)` returns 0 and leaves the array as it was (a null array throws `ArgumentNullException`, a count above the array's length `ArgumentException`), and the timer frequencies and `GetVSyncsPerSecond()` are 0.
- `GL`: `GetGPUProjectionMatrix(projection, renderIntoTexture)` returns the matrix unchanged: the engine records every projection in one convention (camera space looks down negative Z, depth maps to -1 to 1) and the host that draws converts it for its device (the engine's choice).
  The immediate-mode members do not exist.
- `RenderSettings`, `FogMode`, `UnityEngine.Rendering.AmbientMode`, `UnityEngine.Rendering.DefaultReflectionMode`: The scene's environment values: `fog`, `fogMode`, `fogColor`, `fogDensity`, `fogStartDistance`, `fogEndDistance`, `ambientMode`, `ambientSkyColor`, `ambientEquatorColor`, `ambientGroundColor`, `ambientLight`, `ambientIntensity`, `ambientProbe`, `subtractiveShadowColor`, `defaultReflectionMode`, `defaultReflectionResolution`, `reflectionIntensity`, `reflectionBounces`, `customReflectionTexture`, `haloStrength`, `flareFadeSpeed`, `flareStrength`, `skybox` and `sun`.
  A new world starts from a new scene's values and a world unload restores them; writes are stored and read back, `ambientIntensity` is kept within 0 to 8, `reflectionIntensity` within 0 to 1 and `reflectionBounces` within 1 to 5 (the engine's choice).
  The ambient light (`ambientMode`, the sky, equator, ground and flat colours, `ambientIntensity`, `ambientProbe`) and the default reflection (`defaultReflectionMode`, `reflectionIntensity`, `customReflectionTexture`) are the world's one environment record: a scene load of a player plan fills it from the scene's render settings, a script's first write of a value of a section sets that section, and the offscreen host draws from it.
  For a draw that reads `unity_SpecCube0`, the host binds the custom cube in the custom reflection mode when one is set and otherwise the cube baked from the skybox, sets `unity_SpecCube0_HDR` to (`reflectionIntensity`, 1, 0, 0) and packs `unity_SHAr` to `unity_SHC` from the probe (skybox and custom ambient), the flat colour or the trilight gradient, times `ambientIntensity`.
  A probe is stored as the coefficients of the polynomial the shader evaluates (constant, `y`, `z`, `x`, `x*y`, `y*z`, `3*z*z-1`, `x*z`, `x*x-y*y`, with the basis constants and the cosine convolution already in them), so the host only rearranges it into the vectors with no scale.
  A section nobody wrote leaves the host's flat ambient and grey cube.
  A global the world or a command buffer sets replaces either.
  The other values are managed, and the same scene load writes them from the plan's environment, before the scene's `Awake` runs and through the same clamps: `fog`, `fogMode`, `fogColor`, `fogDensity`, `fogStartDistance`, `fogEndDistance`, `subtractiveShadowColor`, `reflectionBounces`, `defaultReflectionResolution`, `haloStrength`, `flareStrength`, `flareFadeSpeed`, `sun` (the scene's light) and `skybox` (a material the plan holds).
  A sun or skybox the plan cannot hold is null, with a line in the plan's differences, and a plan that names a sun that is not a light fails the load with these values untouched.
  A plan without an environment leaves all of them as they were.
  `sun` is null until a scene or script sets it, and the managed values are applied by nothing: a render pipeline reads them and sends what it needs as shader globals.
- `ReflectionProbe`: The type exists as a `Behaviour` so a pipeline can read the static defaults: `defaultTexture` is null and `defaultTextureHDRDecodeValues` is (1, 1, 0, 0).
  Adding one to a `GameObject` throws `NotSupportedException`, because the engine has no probe lighting.
- `RenderParams`, `RenderTargetSetup`, `GraphicsFence`: Value types that the static `Graphics` API takes and returns.
  `RenderParams(material)` starts with layer 0, rendering layer mask 1, priority 0, world bounds of size 10000, shadows cast and received, camera motion vectors and no probes.
  `RenderTargetSetup` holds the buffers, mip, face and slice, and every buffer loads and stores by default.
  A default `GraphicsFence` has passed and has type `AsyncQueueSynchronisation`.
  Drawing through them is not supported yet.
- `LightProbeProxyVolume`: Only the type exists, so draw calls and renderers can refer to it.
  `AddComponent` throws `NotSupportedException`; an instance made with `new` is enabled and has no other members.
- `LightProbesQuery`: A struct whose constructor takes an `Allocator` and whose `Dispose` does nothing.
  `CalculateInterpolatedLightAndOcclusionProbe` and `CalculateInterpolatedLightAndOcclusionProbes` throw `NotSupportedException` naming themselves: the engine bakes and stores no light probes.
- `UnityEngine.Rendering.AsyncGPUReadbackRequest`: A struct that holds no state.
  `done`, `hasError`, `layerCount`, `layerDataSize`, `width`, `height`, `depth`, `Update`, `WaitForCompletion` and `GetData<T>` throw `NotSupportedException` naming the member: the engine reads nothing back from the GPU.
- `GPUDrivenMeshLodInfo`, `GPUDrivenPackedMaterialData`, `GPUDrivenLODGroupData`, `GPUDrivenRendererGroupData`, `GPUDrivenRendererMeshLodData`: Plain structs in `UnityEngine.Rendering` that hold the fields the engine chose (`lodCount` and `lodSlicingEnabled`; `isTransparent`, `isMotionVectorsPassEnabled` and `isIndirectSupported`; `NativeArray` fields such as `lodGroupID`, `rendererGroupID`, `localToWorldMatrix` and `meshLodInfo`).
  The engine does not drive renderers from the GPU, so nothing reads them.
- `Application`: `dataPath`, `streamingAssetsPath`, `persistentDataPath`, `companyName`, `productName`, `version`, `unityVersion` and `platform` come from the host (`DisunityHost.GameEnvironment`).
  `temporaryCachePath` is under the system temporary directory and `identifier` is `com.<company>.<product>`.
  `isPlaying` and `isFocused` are true.
  `isEditor`, `isBatchMode`, `isMobilePlatform`, `isConsolePlatform` and `isShowingSplashScreen` are false.
  `systemLanguage` is English, `internetReachability` is `NotReachable`, and `consoleLogPath`, `absoluteURL`, `buildGUID`, `cloudProjectId` and `installerName` are empty.
  `Quit()` and `Quit(int)` ask `wantsToQuit` (a handler that returns false cancels the quit), raise `quitting`, save `PlayerPrefs` and cancel `exitCancellationToken`; the host decides when the run stops.
  `logMessageReceived` and `logMessageReceivedThreaded` receive each `Debug` message.
  `OpenURL` logs the request and opens nothing.
  `lowMemory`, `focusChanged`, `deepLinkActivated`, `unloading` and `onBeforeRender` accept handlers and never fire.
  `targetFrameRate`, `runInBackground` and `backgroundLoadingPriority` are stored and change nothing.
  `CancelQuit` and `SetStackTraceLogType` do nothing, and `HasUserAuthorization` returns false.
- `PlayerPrefs`: `SetInt`, `SetFloat`, `SetString`, the matching `Get` overloads, `HasKey`, `DeleteKey`, `DeleteAll` and `Save`.
  Values persist as `PlayerPrefs.xml` in the host's persistent data path and are also saved by `Application.Quit`.
  Reading a key as a different type returns the supplied default.
  Without a persistent path, `Save` writes nothing.
  A null key throws `ArgumentNullException` in the setters, and `SetString` rejects a null value with `ArgumentNullException`.
- `ColorUtility`: `TryParseHtmlString` (`#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA` and 23 color names), `ToHtmlStringRGB`, `ToHtmlStringRGBA`

## 2D physics

- `Rigidbody2D`: `bodyType` (Dynamic, Kinematic, Static), `velocity`, `linearVelocity`, `angularVelocity`, `mass`, `gravityScale`, `freezeRotation`, `constraints` (`RigidbodyConstraints2D` freeze position X, Y and rotation), `simulated`, `position`, `MovePosition`, `Sleep`, `WakeUp`, `IsSleeping`, `sharedMaterial`, `interpolation` (None, Interpolate and Extrapolate, including imported settings)
- `Collider2D`: `enabled`, `isTrigger`, `offset`, `attachedRigidbody`, `sharedMaterial`.
- `BoxCollider2D`, `CircleCollider2D`: `size`; `radius`
- `UnityEngine.Tilemaps.TilemapCollider2D`: Collides with the `Tilemap` on its object, following its cells as they change.
  Contacts and queries return it like any other collider.
- `UnityEngine.Tilemaps.Tilemap`: `enabled`, `color`, `tileAnchor`.
  The host sets the grid layout, tile palette and cells with `DisunityHost.ConfigureTilemap`, `SetTile` and `SetCells`, and the `TilemapRenderer` material with `DisunityHost.SetTilemapMaterial` (read with `TilemapMaterial`).
  With `Material.SpriteLit` the tiles take the scene's global 2D lights on their sorting layer, as lit sprites do.
  The script `Tile` and `Grid` APIs are not implemented.
- `PhysicsMaterial2D`: `name`, `friction`, `bounciness`
- `Collision2D`: `collider`, `otherCollider`, `gameObject`, `transform`, `rigidbody`, `contacts`, `contactCount`, `GetContact`.
  A collision carries one contact; `GetContact` with any other index throws `ArgumentOutOfRangeException`.
  `ContactPoint2D` has `point` and `normal`.
- `Physics2D`: `Raycast(origin, direction, distance, layerMask)` (nearest hit), `OverlapCircle(point, radius, layerMask)` (first hit, or null).
  No other `Physics2D` member is defined.
- `RaycastHit2D`: `collider`, `point`, `normal`, `distance`, conversion to `bool`.
  It has no `transform` or `rigidbody`.

`None` draws the last physics pose.
`Interpolate` blends the poses before and after the last fixed step by the remaining fraction of a step, drawing up to one step behind physics.
`Extrapolate` predicts from the completed step pose using the body's current linear and angular velocity over the remaining time, bounded to one fixed step.
Prediction respects frozen axes and rotation; sleeping, disabled, inactive and static bodies are not predicted.
Both presentation modes carry child objects along with the body's drawn pose.
Before the first fixed step, or after a script moves the body outside physics, it draws at its authoritative pose.

Extrapolation is a constant-velocity approximation.
It uses the velocity left by the last collision response but does not predict future gravity or collisions, so the drawn pose can cross geometry before the next step resolves the motion.
Presentation never writes physics state: `transform`, scripts, contacts and queries keep the authoritative step pose.
The native interpolation tags are 0, 1 and 2; other values fail without changing the selected mode.
Synthetic tests in `disunity-ffi/src/physics.rs` cover prediction, child poses, constraints, mode changes and unchanged collision observations.

Physics uses continuous collision detection for all 2D bodies.
Joints, effectors, polygon and edge colliders in C#, and 2D forces and impulses (`Rigidbody2D.AddForce`) are not defined, so code that uses them does not compile. 3D physics is described in the next section.

## 3D physics

The engine has no 3D simulation.
The 3D types are defined so that scripts that mention them compile, and they behave as an empty 3D world.

- `Rigidbody`: `AddComponent<Rigidbody>` throws `NotSupportedException`, so no rigidbody is simulated.
  An instance made with `new` stores its values with Unity's defaults and reads them back: `linearVelocity` (and `velocity`), `angularVelocity`, `linearDamping` (`drag`), `angularDamping` (`angularDrag`), `mass`, `useGravity`, `isKinematic`, `constraints`, `freezeRotation`, `collisionDetectionMode`, `interpolation`, `centerOfMass`, `inertiaTensor`, `inertiaTensorRotation`, `position`, `rotation`, `detectCollisions`, the solver, sleep and maximum-velocity settings, and the include and exclude layer masks.
  `MovePosition`, `MoveRotation` and `Move` set the stored pose, `Sleep`, `WakeUp` and `IsSleeping` set and read a stored flag, and `GetPointVelocity` and `GetRelativePointVelocity` calculate from the stored values.
  `AddForce`, `AddRelativeForce`, `AddTorque`, `AddRelativeTorque`, `AddForceAtPosition`, `AddExplosionForce` and `SetDensity` do nothing, and `GetAccumulatedForce` and `GetAccumulatedTorque` return zero.
  `SweepTest` returns false with a default hit, `SweepTestAll` returns an empty array and `ClosestPointOnBounds` returns the stored position.
- `Collider`, `BoxCollider`, `SphereCollider`, `CapsuleCollider`, `MeshCollider`: `AddComponent` throws `NotSupportedException` naming the component type.
  An instance made with `new` stores `enabled`, `isTrigger`, `contactOffset`, the layer masks, `sharedMaterial` and the shape settings (`center`, `size`, `radius`, `height`, `direction`, `sharedMesh`, `convex`, `cookingOptions`), and never joins a world, so `attachedRigidbody` and `attachedArticulationBody` are null.
  `bounds` is the collider's box in its own space, and `ClosestPointOnBounds` works.
  `ClosestPoint` works for box, sphere and capsule colliders and throws `NotSupportedException` for `MeshCollider`.
  `Collider.Raycast`, `GetGeometry` and `GeometryHolder` throw `NotSupportedException`.
  `material` makes a private copy of `sharedMaterial` the first time it is read.
  A `CapsuleCollider.direction` outside 0 to 2 throws `ArgumentOutOfRangeException`.
  `Mesh` has an identity and no members.
- `Physics`, `PhysicsScene`: Settings such as `gravity`, `defaultContactOffset`, `sleepThreshold`, `bounceThreshold`, `simulationMode`, `queriesHitTriggers` and the solver defaults are stored and read back.
  Every query reports an empty world: `Raycast`, `Linecast`, `SphereCast`, `CapsuleCast`, `BoxCast` and the `Check*` queries return false with a default `RaycastHit`, the `*All` and `Overlap*` queries return empty arrays, and the `*NonAlloc` queries and the `PhysicsScene` array overloads return 0 and leave the buffer untouched.
  `Simulate`, `SyncTransforms`, `RebuildBroadphaseRegions` and `BakeMesh` do nothing.
  `ComputePenetration` returns false with zero direction and distance, and throws `ArgumentNullException` for a null collider.
  `ClosestPoint` transforms through the collider's local `ClosestPoint`.
  `IgnoreLayerCollision` and `GetIgnoreLayerCollision` (a layer outside 0 to 31 throws `ArgumentOutOfRangeException`) and `IgnoreCollision` and `GetIgnoreCollision` store the pairs and change no simulation.
  `ContactEvent`, `ContactModifyEvent` and `ContactModifyEventCCD` accept handlers that are never called.
  `defaultPhysicsScene` is a valid scene, `PhysicsScene.IsEmpty` is true (an invalid scene throws `InvalidOperationException`), and its step members do nothing.
  `GetCurrentIntegrationInfo` reports no integration.
- `PhysicsMaterial`, `RaycastHit`, `Collision`, `ContactPoint`, `ArticulationBody`: `PhysicsMaterial` stores friction, bounce and combine modes, and no simulation reads them.
  A query cannot produce a hit or a contact because no 3D collider is in a world, so `RaycastHit.collider`, `transform`, `rigidbody` and `articulationBody` are null.
  `Collision` has a public constructor that gives it no colliders, bodies or contacts, and `ContactPoint` is a data struct; the engine raises no 3D collision messages.
  `ArticulationBody` is a `Behaviour` with no members, and `AddComponent<ArticulationBody>` throws `NotSupportedException`.
  The contact event structs (`ContactPair`, `ContactPairHeader`, `ContactPairPoint`, `ModifiableContactPair`) and `IntegrationInfo` are data types.

## Sprites, cameras and lights

- `Renderer`: The abstract base of `SpriteRenderer`, `MeshRenderer` and `SkinnedMeshRenderer`: a native `Component` that is not a `Behaviour`, with its own `enabled`.
  The native component holds `enabled`, `forceRenderingOff`, `shadowCastingMode`, `receiveShadows`, `motionVectorGenerationMode`, `lightProbeUsage`, `reflectionProbeUsage`, `renderingLayerMask`, `rendererPriority`, `sortingLayerID`, `sortingOrder`, `allowOcclusionWhenDynamic`, `staticShadowCaster` and the material count; a value outside an enum's range throws `DisunityException`.
  `sortingLayerName` reads the name of the registered layer with `sortingLayerID` (empty for an id no layer has) and sets the id of the named layer; a name no layer has keeps the current layer and logs a warning once per name (the engine's choice), and an unregistered id is stored.
  The layers are `SortingLayer`'s.
  `isVisible` is always false because the host does not draw these yet; a mesh renderer's data is exported (see `MeshRenderer`).
  `localToWorldMatrix` and `worldToLocalMatrix` come from the transform.
  `bounds` is the world box of the mesh bounds of a `MeshRenderer` with a `MeshFilter` mesh (or of a `SkinnedMeshRenderer`'s shared mesh) and the zero box without a mesh; `localBounds` is the mesh bounds (settable on a skinned renderer, otherwise `NotSupportedException`).
  Materials stay in managed memory for reads: `sharedMaterial`, `sharedMaterials`, `GetSharedMaterials` and `SetSharedMaterials` (up to 64, else `DisunityException`); each time the shared materials are set the renderer sends each slot's world material: the material is made in the world when the slot is set, and then follows every change to its shader, queue, keywords, passes and properties.
  The host draws a slot from that world material alone, as it is when the frame is presented: the material's `_Color`, else `_BaseColor`, else white (a negative channel is 0 and a value that is not a number, which the world holds as 0, draws as 0), and the renderer identity of the material's `_MainTex` when that is a `Texture2D` with pixels (0 for no texture, a render texture or an empty `Texture2D`; the window draws an array, a cube or a volume as white because it has no single image).
  A slot with no material draws white with texture 0.
  A property block of the slot or of the renderer overrides the material's values for that slot.
  The slot follows later changes to the material; `material`, `materials`, `GetMaterials` and `SetMaterials` copy the shared materials with `new Material(source)` on first use, name each copy `"<name> (Instance)"`, assign the copies as the shared materials and return the same copies afterwards, and setting a shared material drops them.
  A renderer starts with no material.
  `SetPropertyBlock` (for all materials, or one material index), `GetPropertyBlock` (clears the caller's block, then copies the stored one in) and `HasPropertyBlock` store copies; a block set for all materials is also sent to the world as the renderer's property block (removed by `SetPropertyBlock(null)`), and a block set for one material index below 64 is sent as that slot's block (removed by `SetPropertyBlock(null, index)`) and applies to the draws of that slot only.
  Where the slot's block and the block for all materials set the same property, the slot's block wins, and both sit above the material and the globals.
  A block for an index of 64 or more is stored and reads back, but no slot can draw with it.
  A clone from `Instantiate` has the source's settings, shares the source's material copies (the engine's choice), and copies property blocks
- `SpriteRenderer`: A `Renderer`.
  `sprite`, `color`, `flipX`, `flipY`, `sortingLayer`, `bounds`, `drawMode` and `size` (both stored on the managed component and copied by a clone; every mode draws as simple and `size` starts at zero); `enabled`, `sortingLayerID` and `sortingOrder` are the sprite's own native fields.
  It has exactly one material, and it can be any `Material`: `sharedMaterial`, `material` and `sharedMaterials` keep the managed reference and read it back (`material` makes one named copy of it, as for other renderers), null throws `ArgumentNullException`, and a material list of any other length throws `NotSupportedException`.
  The native sprite keeps only a built-in identity.
  `Material.SpriteUnlit`, `Material.SpriteLit` and copies of them draw as themselves, and any other material draws as the unlit sprite material until shaders execute (the engine's choice).
  A scene plan's sprite renderer takes a built-in material name or the asset index of a planned game material.
  Its other renderer settings are stored on the managed component and start as a sprite has them: no shadows cast or received, no probes.
  `localBounds` is the zero box
- `MeshFilter`: A native component.
  `sharedMesh` stores the mesh's instance id in the native component and keeps the mesh alive (a destroyed mesh throws `ArgumentException`).
  `mesh` makes one copy of the shared mesh on first read, named `"<name> Instance"`, assigns it as the shared mesh and returns it afterwards; setting `mesh` assigns the shared mesh (the engine's choice).
  A `MeshFilter` of a player prefab starts with the planned `Mesh` it references as `sharedMesh`; filters that name one mesh share it, and a clone shares it too.
  The first time a filter holds a mesh the mesh takes a renderer identity and its contents are stored for the host (see `Mesh`); a filter that names another mesh or none forgets the identity it recorded.
  The mesh is exported, not drawn
- `MeshRenderer`: A `Renderer` that draws its object's `MeshFilter` mesh.
  `additionalVertexStreams` is stored, `subMeshStartIndex` is 0.
  One `MeshRenderer` or `SkinnedMeshRenderer` per object.
  `AddComponent`, `GetComponent<Renderer>()`, `Instantiate`, `Destroy` of the component and destroying the object work as for other native components.
  The presentation lists, for each enabled `MeshRenderer` on an active object whose `MeshFilter` holds a mesh with a renderer identity, and each enabled `SkinnedMeshRenderer` that names a mesh and has a placement (see below), whose layer the presented camera's culling mask admits and whose `forceRenderingOff` is false, the object, its matrix in the camera's basis, the mesh identity and the colour and texture each material slot draws.
  A skinned renderer's mesh is drawn in its bind pose, where the skin puts it: at the matrix of its root bone times the root bone's bind pose, which is the matrix every bone's matrix times its bind pose gives while the bones are at rest. A skinned renderer whose root bone is not one of its bones, or whose mesh has no bind pose for it (a player's mesh whose blend weights and blend indices are not four values per vertex builds without bone weights or bind poses, and the log names it), has no placement and is not listed; the snapshot the host draws from counts those renderers once for the frame.
  The host reads the mesh contents by that identity.
  The list is exported, not drawn
- `SkinnedMeshRenderer`: A `Renderer`.
  `quality`, `updateWhenOffscreen` and `localBounds` are stored on the managed component, as are blend shape weights (`GetBlendShapeWeight` is 0 until set; a negative index throws).
  `sharedMesh`, `rootBone` and `bones` are kept on the managed component. The world holds the identity the host draws the mesh by (the mesh takes a renderer identity as a filter's mesh does), the root bone's object and the root bone's bind pose from the shared mesh, which is read when the mesh, the bones or the root bone is assigned; a clone's world skin names the clone's root bone where it is in the cloned hierarchy.
  The engine's `Mesh` holds no blend shapes and nothing deforms the shared mesh yet, so the host draws it in its bind pose: `BakeMesh(Mesh)` and `BakeMesh(Mesh, false)` copy it into the target (the target is emptied without a shared mesh).
  `BakeMesh` throws `NotSupportedException` naming the member, and leaves the target as it was, for a renderer with bones, for a nonzero blend shape weight and for `useScale: true`.
  A copy of the shared mesh is not the baked mesh of a renderer with bones, because the bones pose it and its bounds change with the pose, so the engine refuses where it cannot skin.
  A player's plan gives a skinned renderer bones, from the prefab or from the avatar of its animator, so a renderer a player plans throws like any renderer with bones; a renderer the plan leaves without bones copies its mesh.
  A clone keeps the mesh and settings and points `rootBone` and `bones` at the clones of the original's where those are in the cloned hierarchy
- `ParticleSystem`: A native component that requires a `ParticleSystemRenderer`, which `AddComponent` adds first.
  The system stores every module value and simulates rate over time, bursts, start delay, birth on the shape, local and world simulation space, the scaling mode, ageing, gravity, force, velocity and rotation over lifetime and noise; the rules here are the engine's choices, and the class documentation lists what is not simulated yet.
  Gravity and force add to `Particle.velocity`; velocity over lifetime and noise move a particle without being accumulated, and `totalVelocity` includes what they added in the last step. Force is local to the object, and rotation over lifetime curves are read as radians per second, which is the engine's assumption.
  An enabled module the system holds and does not simulate (trails, custom data, inherit velocity, external forces, limit velocity, orbital, offset or radial velocity, rate over distance) is logged once for each system.
  A looping system with `main.prewarm` starts as if it had run for one duration, without its start delay.
  `Emit(int)` adds particles at once, up to `main.maxParticles`, in any play state.
  `Play`, `Pause`, `Stop` (default `StopEmitting`; `StopEmittingAndClear` removes particles), `Clear`, `Simulate` (steps the system in any play state and leaves that state; with `restart` it first returns particles, time, emission and random numbers to their beginning) and `IsAlive` take `withChildren` and reach child systems.
  A system that `AddComponent` adds is stopped at time 0 whatever `main.playOnAwake` says; `Play` from stopped starts at 0 and from paused resumes.
  A system with `main.playOnAwake` set starts when its object becomes active in the hierarchy, by loading, `SetActive`, `SetParent` or `Instantiate`, before the scripts' `Awake` and `OnEnable` run.
  It stops when the object becomes inactive, and starts again from 0 on the next activation.
  `time` wraps at `main.duration` when looping and stops there otherwise.
  `SetParticles(array, size, offset)` stores particles (the first `offset` kept, then `size` given ones, up to `main.maxParticles`); they age and move like any other and `GetParticles(array, size, offset)` returns them.
  The modules `main`, `emission`, `shape`, `velocityOverLifetime`, `colorOverLifetime`, `sizeOverLifetime`, `noise`, `trails`, `customData` and `textureSheetAnimation` are structs that read and write the system's settings, so a copy writes through.
  Settings and particles live on the managed component. A clone copies the settings, with curves and gradients of its own, and none of the runtime state: it has no particles, is stopped at time 0 and has random numbers of its own, until play on awake starts it. This is the engine's choice. A custom simulation space in the cloned hierarchy points at the clone's.
  A player's plan also sets values that scripts cannot reach: bursts, and the rotation, inherited velocity, force, external force and velocity limit modules.
  Those members, sub emitters and `EmitParams` are not public
- `ParticleSystem.Particle`, `ParticleSystem.MinMaxCurve`, `ParticleSystem.MinMaxGradient`: `Particle` holds position, velocity, lifetimes, start size and color, rotation and angular velocity (the z of the 3D values), seed and `GetCurrentSize` / `GetCurrentColor`, which apply the size and color over lifetime modules at the particle's age.
  `MinMaxCurve` and `MinMaxGradient` have the constant, two-value, curve and gradient modes of the public API with implicit conversion from `float`, `Color` and `Gradient`; `Evaluate(time)` picks the lerp factor from `Random.value` and `Evaluate(time, factor)` takes it
- `ParticleSystemRenderer`: A `Renderer` of kind 2 in the native renderer record, so the common settings (`enabled`, sorting, shadows) are native and clone with the object.
  `renderMode`, `mesh`, `minParticleSize`, `maxParticleSize`, `sortingFudge`, `alignment`, `sortMode`, `trailMaterial`, `velocityScale`, `lengthScale`, `cameraVelocityScale`, `pivot` and `allowRoll` are stored on the managed component.
  Nothing draws particles
- `ShadowCastingMode`, `MotionVectorGenerationMode`, `LightProbeUsage`, `ReflectionProbeUsage`, `SkinQuality`: The enums, with their members and values
- `Sprite`: An `Object`, so it has `name` (the plan's name for a scene or player sprite, otherwise empty), an instance ID, and works with `Resources.Load<Sprite>` and `Resources.LoadAll<Sprite>`.
  Members: `rect`, `pivot` (pixels, from the fractional pivot a sprite is made with), `pixelsPerUnit`, `bounds`, `texture`, `textureRect`, `textureRectOffset`, `border` (left, bottom, right, top) and `packed`.
  `Sprite.Create(Texture2D, Rect, Vector2)` and its overloads with `pixelsPerUnit` (default 100), `extrude`, `SpriteMeshType`, `border` and the fallback physics flag make a sprite over a rectangle of a texture: a null texture throws `ArgumentNullException`, and a rect that is empty or outside the texture, a pivot that is not finite, or pixels per unit that are not finite and positive throw `ArgumentException`.
  A sprite is drawn as its rectangle, so `SpriteMeshType.Tight`, an `extrude` above 0 and `generateFallbackPhysicsShape: true` throw `NotSupportedException` naming `Sprite.Create` and the argument; the overloads without a mesh type pass `SpriteMeshType.FullRect` and make the full rectangle with no extrusion and no physics shape, so only a `Tight` mesh type given by name is refused.
  A sprite of the scene is created by the host with `DisunityHost.CreateSprite` and has no managed texture, so `texture` is null, `textureRect` is `rect` and `border` is zero.
  `associatedAlphaSplitTexture` is null: the engine has no split-alpha textures.
  A sprite from a player's resources, a sprite a player scene's script field references (planned as a scene asset with the texture it draws, read from the player's file) or `Sprite.Create` keeps its `Texture2D`, and the renderer draws it from the texture's stored bytes (see `Texture2D` from a player's resources); a sprite whose texture has a format the host cannot draw is left out of the frame and its texture is named once on stderr.
- `UnityEngine.U2D.SpriteAtlas`: An `Object` with `spriteCount`, `GetSprites(Sprite[])`, `GetSprite(name)`, `CanBindTo(sprite)`, `tag` and `isVariant`.
  `GetSprites` fills the array from its start with copies, so renaming a returned sprite leaves the atlas's own sprites alone; `GetSprite` returns the atlas's own sprite.
  A player's atlases load from its `Resources` with their sprites in the planned order.
- `Texture2DArray` from a player's resources: `Resources.Load<Texture2DArray>` and script fields return one array per planned asset with the planned size, slice count, `GraphicsFormat`, mip count, `isReadable`, sampler settings and bytes.
  The plan's byte count must equal what the format, size, slice count and mip levels need, or the load fails naming the array and both sizes; a format with no `TextureFormat` keeps the planned byte count.
- `Texture2D` from a player's resources: `Resources.Load<Texture2D>` returns a texture with the planned size, format, mip count, `isReadable`, `filterMode`, wrap modes, `anisoLevel` and `mipMapBias`, holding the planned bytes (`GetRawTextureData`).
  The plan's byte count must equal what the format, size and mip levels need, or the load fails naming the texture and both sizes.
  Only 2D textures of one image load.
  A texture takes a renderer identity from 2^40 up the first time a sprite is made over it, so it cannot meet the identities of scene textures, which count up from the scene load's first texture identity.
  At that moment, and on each `Apply` after it, the texture passes its `TextureFormat`, size, mip count, linear flag and raw bytes to the host (`disunity_texture_store`), which keeps them for the life of the world; a texture of no size passes nothing.
  The game-program upload reads them (`DisunityHost::player_texture`) and keeps Alpha8 atlas values raw as white with their original alpha, so a game shader can apply its own distance-field edge function. RGBA32, RGB24 and Alpha8 are uploaded as RGBA8, DXT1 and DXT5 as BC1 and BC3, and BC4 as BC4, the last three in DX10 DDS containers in their sRGB forms when the texture is not linear. The engine-owned UI path converts an Alpha8 distance atlas to white with coverage `clamp((d - 0.5) * 2 * spread + 0.5, 0, 1)`; a zero spread passes coverage atlases through unchanged.
  Only the base level is drawn, rows are turned top first for the sprite UVs, and a block-compressed texture needs a height that is a multiple of four.
  BC7 is decoded to RGBA8 (all eight modes; sRGB when the texture is not linear) and drawn.
  BC6H, crunched and any other format are not drawn yet, and the sprites and UI graphics over them are left out with the texture named once on stderr.
- `Material`: `Material.SpriteUnlit` and `Material.SpriteLit` are the built-in sprite materials the native 2D pipeline draws; destroying either throws `InvalidOperationException`.
  `new Material(Shader)`, `new Material(Material)` and `new Material(BuiltinSpriteMaterial)` build a managed material; `Material(string)` and `Material.Create` throw `NotSupportedException`.
  A managed material stores `shader`, `color`, `mainTexture`, texture offset and scale, `renderQueue`, `enableInstancing`, `doubleSidedGI`, `globalIlluminationFlags`, keywords (setting `shaderKeywords` or `enabledKeywords` to null clears them), pass enable flags, override tags and typed properties (float, int, integer, vector, color, matrix, texture, buffer, constant buffer and arrays), with `Set`, `Get` and `Has` forms.
  `HasProperty` is true only for a property that was set, because shader property declarations are not loaded, and an unset property reads as zero, a matrix as identity and a texture as null.
  `CopyPropertiesFromMaterial` and `Lerp` work on the stored values.
  `SetPass(pass)` checks the pass against the shader's declared `passCount` (a shader without a declared pass count throws `NotSupportedException` from `Shader.passCount`); a pass outside 0 to `passCount - 1` logs an error naming the material, the pass and the count and returns false, leaving the earlier active pass (the engine's choice), and any other pass returns true and, for a material that has a world material, becomes the world's active pass.
  Immediate-mode draws (`Graphics.DrawMeshNow`, `GL`) are still unsupported, so nothing draws with the active pass.
  `GetTag(tag, searchFallbacks, defaultValue)` returns the material's override tag, else the tag the shader declares in its first sub-shader (the tags a player's plan carries), and with `searchFallbacks` else the tag of the shader's fallback shader and that shader's fallback in turn, else the default; tag names match in any case, in the material's override tags and in the shader's alike (`SetOverrideTag("queue", ...)` overrides the shader's `QUEUE`).
  The shaders the engine defines itself (`Hidden/InternalErrorShader`, the fallback of a material with no shader; `Sprites/Default`; the lit sprite shader; `UI/Default`) declare no tags and no fallback, so `GetTag` returns `defaultValue` for them unless the material overrides the tag. A player's plan that declares a shader of one of these names replaces the engine's declaration, in either order, and its tags are read.
A shader a host registers without declaring its tags throws `NotSupportedException` naming `Material.GetTag` for a tag the material does not override, and so does a search of fallbacks that reaches a fallback whose declaration is unknown or whose shader the engine does not have.
  `GetPassName(pass)` returns the name of a pass of the shader's first sub-shader as the player's plan declares it (empty for an unnamed pass); a pass outside 0 to `passCount - 1` logs an error naming the material, the pass and the count and returns the empty string (the engine's choice).
  `FindPass(name)` returns the index of the first pass with that name, ignoring case (the engine's choice), or -1 when none has it, and throws `ArgumentNullException` for null.
  Both throw `NotSupportedException` naming the member for a shader whose pass names nothing declared (the built-in sprite shaders, until a plan declares them).
  `CopyMatchingPropertiesFromMaterial`, `GetBuffer` and `GetConstantBuffer` throw `NotSupportedException`.
  `ComputeCRC` is the CRC-32 (the one of zlib) of the shader name, the render queue set on the material, the enabled keywords in sorted order, the override tags and every set property as kind, name and value in a stable order: equal materials give equal values and a change to any of those changes it.
  Textures and buffers count by object identity, and the value matches no other engine's hash (the engine's choice).
  A sprite renderer uses only the choice between the two sprite materials, and draws a material that is neither as the unlit one.
  A mesh renderer slot, a blit and a camera's offscreen work draw with the material's world material (a blit, `DrawMesh` and `DrawProcedural` read the material as it was when called, so a later `SetTexture`, `SetFloat`, keyword or other change on the same material changes no draw already recorded): a material gets one when it is first put in a renderer slot or blitted with, is sent whole then, and follows `shader`, `renderQueue`, keywords, `SetShaderPassEnabled` and its float, int, integer, vector, color, matrix and texture properties (with offset and scale) as they are set; array and constant buffer properties stay in managed memory.
  `SetBuffer` with a `ComputeBuffer` also binds the buffer's world buffer to the property name in the world's material as a structured buffer, replaces the binding of the same name, and removes it when the buffer is null or released; the graphics snapshot copies the buffer's contents once for the draws that use the material, so a host can upload it.
  `SetBuffer` with a `GraphicsBuffer` is kept by the material and not bound in the world (a `GraphicsBuffer` reaches the world only through a batch draw), and it removes a compute buffer bound under the same name.
  The buffer's contents reach the host as the CPU last wrote them; nothing refreshes them from the GPU.
  A null texture is sent as no texture.
  A texture that is neither a `Texture2D` with pixels, a stored array, cube or volume, nor a live render texture (a destroyed texture, an empty `Texture2D`, an array, cube or volume the host cannot store, or a kind the world does not hold) is sent as a texture that was named and not sent, which the world reads as no texture and the host's stand-in report counts as `not-loaded`.
  The world holds finite values only, so a NaN or infinite component of a float, vector, matrix, scale or offset is sent as 0 (the engine's choice).
  Destroying the material removes its world material.
  A copy of a sprite material keeps the sprite identity and is not the material a renderer draws with, so editing the copy changes no frame.
  A player's plans build the materials their script fields, renderer slots and resources reference as `new Material(shader)` named as the player names them, with the player's own render queue (-1 is the shader's), valid keywords, override tags, disabled passes, floats and ints (`SetFloat`, `SetInt`), colors (`SetColor`) and texture slots (`SetTexture`, scale and offset; a slot with no texture is present and null, and a slot whose texture is not planned (a cube, a volume or a 2D texture the plan does not build, or a reference it does not hold) is present and holds an empty texture the world reads as named and not sent).
  A material whose shader is missing or did not plan gets the shader `Hidden/InternalErrorShader` (the engine's choice).
  Every reference to a material is one object, `Resources.Load<Material>` and `Resources.LoadAll<Material>` return it, a renderer's `sharedMaterials` hold it, and loading a material that did not decode throws `InvalidOperationException` naming the cause; a field that references it binds null.
- `Camera`: `enabled`, `clearFlags` (Skybox and Solid Color clear to the background colour; Depth and Nothing keep a lower camera's output, see below for how a frame with one camera treats them), `backgroundColor`, `orthographic`, `orthographicSize` (zero or negative throws `DisunityException`), `fieldOfView` (the engine's choice is to clamp a write to 0.00001 to 179 degrees and read the clamped value back, so a script that derives it from the scene bounds does not fail; NaN throws `DisunityException`), `nearClipPlane` (a write below 0.01 is clamped to 0.01) and `farClipPlane` (a write within 0.01 of the near plane is clamped to the near plane plus 0.01; NaN throws for both), `depth` (whole numbers; a fractional value throws `ArgumentException`), `cullingMask`, `rect`, `pixelRect`, `pixelWidth`, `pixelHeight`, `scaledPixelWidth`, `scaledPixelHeight`, `aspect` and `ResetAspect`, `targetDisplay`, `targetTexture`, `activeTexture`, `cameraType`, `depthTextureMode`, `allowHDR`, `allowMSAA`, `allowDynamicResolution`, `useOcclusionCulling`, `projectionMatrix`, `nonJitteredProjectionMatrix`, `worldToCameraMatrix`, `cameraToWorldMatrix` and the reset methods, `WorldToViewportPoint`, `WorldToScreenPoint`, `ViewportToWorldPoint`, `ScreenToWorldPoint`, `ScreenToViewportPoint`, `ViewportToScreenPoint`, `ViewportPointToRay`, `ScreenPointToRay`, `main` (the first enabled camera tagged `MainCamera`), `allCameras`, `allCamerasCount`, `GetAllCameras` and `CopyFrom`.
  The matrices and conversions are computed for orthographic and perspective lenses with OpenGL conventions.
  A frame presents the enabled camera with the highest depth that draws to the screen and clears (clear flags Skybox or Solid Color), orthographic or perspective (a perspective camera needs a near plane above zero).
  A camera with clear flags Depth or Nothing lays over a lower camera; a frame has one camera, so the engine's choice is to present the base camera and leave the overlay camera out, and an overlay camera with no clearing camera below it is presented as the base, starting from its background colour (the engine's choice).
  A camera with a `targetTexture`, target buffers or a `targetDisplay` other than 0 does not draw to the screen, so it is never the presented camera, whatever its depth.
  A replaced `projectionMatrix` on the presented camera is kept for scripts, and the frame is drawn with the lens settings (field of view or orthographic size, near and far), as the engine's choice; a replaced `worldToCameraMatrix` or a partial `rect` on the presented camera is stored and fails when a frame is prepared.
  `renderingPath`, `opaqueSortMode`, `usePhysicalProperties`, `stereoTargetEye` and `layerCullDistances` (32 values; another length throws `ArgumentException`) are stored and change no frame.
  `current` is always null, `stereoEnabled` is false, and the conversion overloads that take a `MonoOrStereoscopicEye` throw `NotSupportedException` for an eye other than `Mono`.
  `Render` with a `targetTexture` records a camera render into it as offscreen work (the texture is created if needed) and draws nothing itself: the host executes it with the camera's culling mask, clear flags, lens and pose as they are then, and it draws the renderers that are drawable when `Render` is called, so a script that switches an object on for the call and off after it (a bake into a render texture) gets that object drawn.
  `Render` without a target throws `NotSupportedException`: the host draws the screen from the frame's selected camera and has no explicit screen request.
  `RenderWithShader` completes without drawing: it validates (a null shader or a destroyed camera throws), leaves `targetTexture` and `RenderTexture.active` as they are, and logs a warning the first time it is called in a world.
  While a render pipeline is current (see "When the host renders" below), `Render` renders through it instead: the pipeline's `Render` runs once with that camera alone and no camera render is recorded, and called from inside a pipeline's `Render` it throws `InvalidOperationException` (the engine's choice).
  `TryGetCullingParameters(out parameters)` and the `stereoAware` form fill a `ScriptableCullingParameters` from the camera and return true: the layer mask, the six planes of the view volume, the product of the projection and view matrices, the position, the level of detail parameters, the quality settings' shadow distance stopped at the far plane, the 32 layer cull distances, and no culling options (the engine has no light, probe or occlusion culling); `stereoAware` changes nothing because the engine has no stereo.
  It returns false, with the parameters empty, for a camera whose view has no pixels or whose matrices are not finite, and throws `InvalidOperationException` for a destroyed camera.
  `SetTargetBuffers(color, depth)` (one buffer or an array of one to eight) gives the camera the color buffers of those render textures, in the order of a pass's fragment outputs, and the depth buffer of another or the same render texture (`default` for no separate depth, so Play uses the first color texture’s depth); it replaces `targetTexture`, which then reads null, and setting `targetTexture` (null too) replaces the buffers, as in Unity.
  It throws `ArgumentException` for none or more than eight colors, one texture twice, a depth buffer given as a color or the reverse, a destroyed texture or sizes that differ, and keeps the buffers the camera had.
  A camera with buffers does not draw to the screen, `Render` with buffers outside a render pipeline throws `NotSupportedException` (the camera's own render has one target), and a pipeline's `SetupCameraProperties` records the buffers with the camera target.
  The stereo matrix members throw `NotSupportedException`.
  A player plan builds each of these settings from the serialized camera.
  `AddCommandBuffer`, `RemoveCommandBuffer`, `RemoveCommandBuffers`, `RemoveAllCommandBuffers`, `GetCommandBuffers` and `commandBufferCount` keep the attached command buffers by event, in the order added; a buffer may be attached more than once, and removing it from an event removes every attachment there.
  A null buffer or an undefined event throws.
  The attached buffers are always empty, since recording throws, so the renderer has nothing to run at their events.
  `Instantiate` does not copy attachments.
- `SortingGroup`: A native `Behaviour` in `UnityEngine.Rendering`, one per object, so a second `AddComponent` is rejected and the first stays.
  Its enabled state, `sortingLayerID`, `sortingOrder` and `sortAtRoot` are stored natively and a clone has its own.
  `sortingOrder` is stored as given, without clamping to 16 bits, as `Renderer.sortingOrder` is (the engine's choice).
  `sortingLayerName` follows the renderers: it reads the registered name of `sortingLayerID`, and sets the id of the named layer or, for an unregistered name, keeps the layer and logs a warning once per name.
  The renderers of the object and its descendants sort as one unit at the group's layer and order, and among themselves by their own. A nested group sorts inside its parent group, or against the root when `sortAtRoot` is set.
  The engine's own choices: a disabled group, or one on an inactive object, does not group. In lists that sort by layer and distance, groups of equal layer and order sort by the distance of the outermost group's object, then by component handle; members keep their own keys and do not use their own distance. An ungrouped renderer of that layer and order comes before a group when distance does not separate them. World sprite quads have no distance sort.
  `UpdateAllSortingGroups()` does nothing, because each frame reads the current group settings.
  A script's `[RequireComponent(typeof(SortingGroup))]` makes `AddComponent` add it first, and `GetComponentInParent<SortingGroup>` finds it
- `AudioListener`, `GUILayer`, `FlareLayer`: Exist as enable-able components.
  There is no audio output.
  `AudioListener.volume` (clamped to 0 through 1) and `AudioListener.pause` are stored.
- `Skybox`: A camera-side component the world holds with its enabled flag, as `FlareLayer` is.
  `material` starts null and stays in the managed component; nothing draws a camera's own sky with it yet.
- `AudioSource`, `AudioClip`: The types exist so code that refers to them loads.
  `AddComponent<AudioSource>` throws `NotSupportedException`, and every member (`Play`, `Pause`, `UnPause`, `Stop`, `isPlaying`, `clip`, `volume`, `minDistance`, `PlayClipAtPoint`, `AudioClip.Create`, `channels`, `samples`, `length`, `GetData`, `SetData`) throws `NotSupportedException` naming the member.
- `UnityEngine.Rendering.Universal.Light2D`: A `MonoBehaviour` for global lights: `color`, `intensity`, `affectedSortingLayers`, blend style 0 and `lightType` Global.
  Setting any other `lightType` or `blendStyleIndex` throws `UnsupportedLight2DException`.
  `ShadowCaster2D` exists, and constructing one throws `UnsupportedLight2DException`.
- `Playables.PlayableAsset`, `Playables.PlayableBehaviour`: The bases a timeline package derives its assets and behaviours from.
  A `PlayableAsset` is a `ScriptableObject` (created, enabled and destroyed as one) with an infinite `duration` and no `outputs` until a derived class overrides them; `CreatePlayable` is abstract.
  Every `PlayableBehaviour` hook does nothing until overridden, and `Clone` returns a separate behaviour with the same field values.
- `Playables.IPlayable`, `IPlayableAsset`, `IPlayableBehaviour`, `IPlayableOutput`, `INotification`, `INotificationReceiver`, `IExposedPropertyTable`: Public interfaces with the members a timeline package implements.
- `Playables.Playable`, `PlayableHandle`, `PlayableOutput`, `PlayableOutputHandle`, `ScriptPlayable<T>`, `ScriptPlayableOutput`, `Animations.AnimationPlayableOutput`, `Animations.AnimationMotionXToDeltaPlayable`: Structs for graph nodes and outputs.
  The engine does not evaluate playable graphs, so none exist: each value is the null value, which is not valid and equals every other null value, and `Create`, `GetPlayableType`, `GetBehaviour`, `GetTarget` and `SetTarget` throw `NotSupportedException` naming the member.
- `Playables.PlayableGraph`: A struct.
  A default graph is not valid, and `Create`, `Play`, `Stop`, `Evaluate`, `Destroy`, the counts, `GetOutput`, `GetRootPlayable`, `GetResolver` and the time update mode throw `NotSupportedException` naming the member.
- `Playables.PlayableDirector`: A `Behaviour` (it cannot be added to a `GameObject` by `AddComponent`; a prefab that holds one loads it as an unsupported component) that keeps its `enabled` flag and throws `NotSupportedException` naming the member for playback, time, assets, bindings, reference values and the `played`, `paused` and `stopped` events.
- `Playables.PlayableBinding`, `Playables.FrameData`, `ScriptPlayableBinding`: `PlayableBinding` holds `streamName`, `streamType`, `sourceObject` and `outputTargetType`, with `DefaultDuration` (infinity) and an empty `None`; `FrameData` holds the per-frame values a hook receives; `ScriptPlayableBinding.Create` throws `NotSupportedException`.
- `PropertyName`, `ExposedReference<T>`: A `PropertyName` is an integer id that is a hash of its text (the engine's choice); the empty text and a default value are the null name, and a string converts implicitly.
  `ExposedReference<T>.Resolve` returns the table's object for the name when the table holds it (null if it is of another class), else the default value.
- `LowLevel.PlayerLoopSystem`, `LowLevel.PlayerLoop`, `PlayerLoop.Initialization`, `EarlyUpdate`, `FixedUpdate`, `PreUpdate`, `Update`, `PreLateUpdate`, `PostLateUpdate`: `PlayerLoopSystem` is data: `type`, `subSystemList`, `updateDelegate` and the two function pointers.
  `GetDefaultPlayerLoop` returns a root whose children are the seven phase types in that order, with nothing under them: the engine runs its own steps natively and lists none of them.
  `SetPlayerLoop` stores a copy and `GetCurrentPlayerLoop` returns a copy of the last loop set, or the default; unloading the world restores the default.
  Each `updateDelegate` a loop adds under a phase runs once a frame, in tree order with a system before its children: `Initialization`, `EarlyUpdate` and `PreUpdate` before the frame's scripts (so `PreUpdate` also runs before the fixed steps), `Update` after the scripts' `Update`, their coroutines and the main thread's posted work, `PreLateUpdate` after the scripts' `LateUpdate`, and `PostLateUpdate` before the frame is drawn.
  A system a loop adds at the top level runs with the phase before it, after that phase's own systems, or first in the frame when it comes before `Initialization`; the services scheduler adds its system after `PostLateUpdate` that way.
  A delegate that throws is logged as an exception and the others still run.
  `SetPlayerLoop` throws `NotSupportedException` naming itself for a top level that does not hold the seven phases once each in order, a delegate on the root, and a delegate under `FixedUpdate` or in a top-level system between it and `PreUpdate`, because fixed steps run natively with no managed point per step; the native function pointers are not called.
- `UnityEngine.U2D.Light2DBase`: An abstract `MonoBehaviour` with no members, the base a render pipeline package derives its own 2D light from.
  The engine's `Light2D` does not derive from it.
- `Light`: A native component, not drawn yet: the engine renders no 3D lights, so nothing is lit by one.
  It is a `Behaviour` and not a `MonoBehaviour`, so `GetComponents<MonoBehaviour>()` and `FindObjectsByType<MonoBehaviour>` do not return it.
  `type`, `color`, `intensity`, `range`, `spotAngle` (clamped to 1 through 179), `innerSpotAngle` (clamped to 0 through `spotAngle`; a smaller `spotAngle` lowers it), `shadows`, `shadowStrength` (clamped to 0 through 1), `shadowBias`, `shadowNormalBias`, `shadowNearPlane`, `shadowResolution` (`FromQualitySettings` or a level from `Low` to `VeryHigh`; any other value is rejected), `cullingMask`, `renderingLayerMask`, `bounceIntensity`, `colorTemperature`, `useColorTemperature`, `cookieSize`, `cookie`, `lightmapBakeType` and `enabled` are stored in the native light.
  A write the native side rejects throws `DisunityException` and changes nothing: a negative or non-finite `intensity`, `range`, `cookieSize` or `bounceIntensity`, a `colorTemperature` that is not above zero, a non-finite `color` or shadow bias, and a NaN angle or `shadowStrength`.
  A disabled light keeps its settings.
  Command buffers attach by `LightEvent` as on `Camera`.
  `flare` and `renderMode` are not defined.
  `Instantiate` gives the clone its own native light with the same settings.
  A player plan builds each light from the serialized one.
  `bakingOutput` reports a light that was never baked (not baked, `Realtime`, `IndirectOnly`, mask channel and probe occlusion index -1), since the engine bakes no lighting; setting it throws `NotSupportedException`.
- `UnityEngine.Rendering.Universal.UniversalAdditionalCameraData`: Base camera without post-processing or antialiasing.
  `renderShadows` turns the directional shadows of a lit 3D scene on and off in `play`'s window; it is off for camera data a script adds, and a loaded scene uses the value it was saved with.
  Enabling an unsupported option (`renderPostProcessing`, `antialiasing` other than `None`, `requiresDepthTexture`, `requiresColorTexture`, `renderType` other than `Base`, `stopNaN`, `dithering`, a `requiresDepthOption` or `requiresColorOption` of `On`, or a renderer index other than -1 and 0 in `SetRenderer`) throws `UnsupportedCameraSettingException`.
  `volumeLayerMask` and `allowXRRendering` are stored.

## Textures, shaders and device information

These types keep their state in managed memory.
Nothing in this section is drawn: the renderer receives no texture, shader or material setting from it.

- `Texture2D`: Constructors for the supported `TextureFormat`s, `GraphicsFormat`s and `DefaultFormat`s, with mip counts and creation flags (a zero width or height makes an empty texture with one level and no texels, which refuses single-pixel reads and writes); `width`, `height`, `format`, `mipmapCount`, `isReadable`, `filterMode`, `wrapMode` (and per-axis modes), `anisoLevel`, `mipMapBias`, `Apply` (regenerates smaller mip levels from the level above by averaging 2 by 2 texels), `Reinitialize` and `Resize`, `GetRawTextureData`, `GetPixelData`, `LoadRawTextureData`, `SetPixelData`, `GetPixel`, `SetPixel`, `GetPixels`, `SetPixels`, `GetPixels32`, `SetPixels32` and `GetPixelBilinear`.
  Pixel access starts at the bottom left, wraps by the texture's wrap modes and stores colors as given, without sRGB conversion.
  `Texture2D.whiteTexture`, `blackTexture`, `redTexture`, `grayTexture`, `linearGrayTexture` and `normalTexture` are 4 by 4 textures that are not readable.
  A size outside 1 to 16384 throws `ArgumentException`; a crunched format, or a format the engine cannot allocate, throws `NotSupportedException`.
  A texture that is not readable throws `InvalidOperationException` from the pixel and raw-data members.
  Formats without a codec (compressed formats and signed formats such as `R8_SNorm`) keep their bytes and throw `NotSupportedException` from the pixel members.
  `ReadPixels(rect, destX, destY[, recalculateMipMaps])` copies a rectangle of `RenderTexture.active` into the texture: the world records the read after the offscreen work that drew the render texture, the host's flush executes that work and answers with the texels the render texture stores (an sRGB texture is not decoded), and the destination format encodes the texels directly into its CPU backing, bottom row first.
  The rectangle position is floored and its size rounded to whole texels; a rectangle outside the render texture or with a negative size throws `ArgumentException`, and an empty one copies nothing.
  The part of the rectangle that lands outside the texture is dropped (the engine's choice).
  With no flush handler, or a flush that fails, the texels stay as they were and the call does not throw.
  `recalculateMipMaps` (true for the overload without it) requests smaller levels from the new base level. `Apply(true)` can supersede that request after another edit. The engine resolves the request before exposing smaller levels or publishing the texture. A writable view already handed out can bypass those boundaries, so requests stay synchronous while a view aliases the storage. `Apply(false)` retains the last requested smaller levels; the change reaches the GPU copy on `Apply`.
  `Apply` publishes changed contents for a texture with a renderer identity, increments the update count, and can drop readability even when there are no bytes to publish.
  `GetPixels` and `GetPixels32` each return an independent array decoded in the stored format’s channel order.
  With no active render texture (the screen) the call throws `NotSupportedException` naming `Texture2D.ReadPixels from the screen`.
  `CopyPixels`, `Compress`, `PackTextures`, `GenerateAtlas`, `CreateExternalTexture` and `UpdateExternalTexture` throw `NotSupportedException`.
  Streaming and mipmap limits are stored or read as zero, `GetNativeTexturePtr` returns zero and `graphicsTexture` throws `NotSupportedException`.
- `Texture2DArray`: A `Texture` of equally sized slices held in managed memory, each slice with its whole mip chain, in `TextureFormat`, `GraphicsFormat` and `DefaultFormat` constructors with a mip chain flag or count.
  `depth`, `format`, `isReadable`, `dimension` (`Tex2DArray`), `GetPixels`, `GetPixels32`, `SetPixels` and `SetPixels32` by array element and mip level, and `Apply(updateMipmaps, makeNoLongerReadable)` work for the formats with a codec (the same set as `Texture2D`); a size outside 1 to 16384, a depth outside 1 to 2048 or a mip count below 1 throws `ArgumentException`.
  Compressed formats keep their bytes and their pixel members throw `NotSupportedException` naming the member.
  An array loaded from a player's resources can also have a `GraphicsFormat` with no `TextureFormat` (the terrain atlases use 87, 96 and 100 and the small data arrays use 52); it keeps the planned bytes, `format` throws `NotSupportedException` and `graphicsFormat` reports the value.
  A material or a property block that holds an array sends it to the host as an asset texture under a renderer identity, and the host stores its bytes, layer count (`depth`), dimension (`Tex2DArray`) and `GraphicsFormat` under that identity as it does for a `Texture2D`; `Apply` stores them again and a sampler change reaches the host.
  The host uploads every mip level of every layer in the order the engine stored them, as one layered texture, and a draw reads each layer by its index.
  Alpha8, RGB24, RGBA32, ARGB32 and BGRA32 layers are read as RGBA8 texels, in sRGB unless the array is linear.
  DXT1 and DXT5 layers (by `GraphicsFormat` 96, 97, 100 and 101 or by `TextureFormat`) go up as the blocks they are, in the colour space the `GraphicsFormat` names (by `TextureFormat`, the array's own), and only to a device that samples blocks and for a base level of whole 4x4 blocks.
  The four-byte `GraphicsFormat` 88 goes up as RGBA8 in the order it is stored, in the colour space the array states.
  The four-byte `GraphicsFormat` 87 (the terrain atlases' normal, metallic and roughness maps) is stored blue, green, red, alpha and goes up as sRGB RGBA8 with the blue and red bytes exchanged, so a shader reads its red from the stored red byte; a cube or a 3D texture in 87 gets the same exchange.
  An array in any other format (BC7, BC4 and the other block formats, or a `GraphicsFormat` with no `TextureFormat` that is not listed above) is refused by name, and the draws that sample it are left out.
  A destroyed array is sent as no texture, and so is one with no bytes, one whose bytes are not a whole number of layers or one of more than 512 MiB, which logs a warning naming it.
- `RenderTexture`, `RenderTextureDescriptor`: The description and the created state of a render texture: size, formats, depth, mip settings, sampler (`wrapMode`, `filterMode`, `anisoLevel` and `mipMapBias`, which a setter sends to the world's render texture and which raise its generation), anti-aliasing (1, 2, 4 or 8, otherwise `ArgumentException` or `ArgumentOutOfRangeException`), dimension, `Create`, `Release`, `IsCreated`, `active`, and `GetTemporary` and `ReleaseTemporary` with a pool of 64 released textures.
  A render texture has a render texture in the world (size, graphics format, depth bits (0, 16, 24 or 32), mip count, sRGB, dimension, volume depth and whether the host regenerates the mips itself): a 2D texture or a cube sends one slice and a cube is square, a 3D texture or an array sends `volumeDepth` (1 to 2048), a cube array is square with whole cubes of six faces, and a descriptor of any other dimension throws `ArgumentException`.
  The host reads the shape from the graphics snapshot, so it can make array and volume textures for compute work.
  `autoGenerateMips` is sent as 1 only when `useMipMap` is on (a texture without mips sends 0), and setting it on a created texture sends the description again and raises its generation.
  `Create` makes it or sends the new description, and it keeps its id across `Release` and `Create` until the texture is destroyed.
  The host keeps the pixels drawn into the world's texture across a sampler edit, `Release` and `Create`, and makes new, empty storage only when the size, format, depth bits, mip count, sRGB flag or dimension changes.
  The managed texture holds no pixels; the host draws into the world's.
  Changing the size, format or other allocation settings of a created texture throws `InvalidOperationException` until `Release`.
  `ReleaseTemporary` of a texture `GetTemporary` did not hand out throws `ArgumentException`.
  `DiscardContents`, `ResolveAntiAliasedSurface`, `ApplyDynamicScale` and `MarkRestoreExpected` do nothing, `GenerateMips` counts an update and, on a texture with `useMipMap` on and `autoGenerateMips` off, records a request in the world's offscreen list, in order with the frame's other work, for the host to fill mip levels 1 and up from level 0 (a texture that fills its own mips, or has none, logs an error and records nothing; a texture not yet created is created first), and `ConvertToEquirect` throws `NotSupportedException`.
  `RenderTargetIdentifier` and `RenderBuffer` are data structs.
  A player's plans build render textures from their object (size, color and depth formats, anti-aliasing, mip flags, dimension, filter, anisotropy and wrap modes): `Resources.Load<Texture>` and `Resources.Load<RenderTexture>` return the same object that script fields and material texture slots hold, and one that did not decode throws `InvalidOperationException` naming the cause.
- `Texture3D`: A `Texture` of width x height x depth voxels held in managed memory, in `TextureFormat`, `GraphicsFormat` and `DefaultFormat` constructors with a mip chain flag or count.
  Each mip level halves all three sizes (not below one) and stores its depth slices one after another; a chain runs 1 + log2 of the largest side.
  `depth`, `format`, `isReadable`, `dimension` (`Tex3D`), `GetPixel` and `SetPixel` by voxel, `GetPixels`, `GetPixels32`, `SetPixels` and `SetPixels32` for a whole level (x first, then y, then z) and `Apply(updateMipmaps, makeNoLongerReadable)`, which averages up to eight voxels per mip voxel, work for the formats with a codec (the same set as `Texture2D`).
  A size outside 1 to 2048, a mip count below 1 or a voxel or level that does not exist throws `ArgumentException`, and a volume over the array size limit throws `NotSupportedException`.
  Compressed formats keep their bytes and their pixel members throw `NotSupportedException` naming the member.
  A material or a property block that holds a volume sends it to the host as an asset texture under a renderer identity, and the host stores its slices (`depth`), the 3D dimension and `GraphicsFormat` under that identity as it does for a `Texture2D`, with the bytes of the whole mip chain (each level with its own slices); `Apply` stores them again, a sampler change reaches the host, and the host draws the shader slots that declare a 3D texture from it.
  A destroyed volume is sent as no texture, and so is one with no bytes or more than 512 MiB, which logs a warning naming it.
  A player's plans build volumes from their object (size, depth, `GraphicsFormat`, mip count, sampler and bytes).
- `Texture`: The base of `Texture2D`, `Texture2DArray`, `Texture3D`, `Cubemap` and `RenderTexture`: sampler settings, `wrapMode`, `wrapModeU`, `wrapModeV`, `wrapModeW`, `filterMode`, `anisoLevel` and `mipMapBias` (a `Texture2D`, `Texture2DArray`, `Texture3D` or `Cubemap` the host holds sends them to the host when it is stored and whenever a setter changes one, and a value the host cannot hold clamps to its range, with a bias that is not a number sent as 0), `updateCount`, `isDataSRGB`, `texelSize`, and the global settings `globalMipmapLimit`, `anisotropicFiltering` and `SetGlobalAnisotropicFilteringLimits`, which are stored and applied to no texture.
  The streaming and memory statistics read 0.
- `Shader`: A shader exists once the host registers it with `DisunityHost.RegisterShader`, and `Shader.Find` returns only registered shaders.
  `PropertyToID` returns the same number for the same name (the numbers are the engine's own).
  The global properties (`SetGlobalFloat`, `SetGlobalInt`, `SetGlobalInteger`, `SetGlobalVector`, `SetGlobalColor`, `SetGlobalMatrix`, `SetGlobalTexture`, `SetGlobalBuffer`, `SetGlobalConstantBuffer`, the array forms, and the `GetGlobal` forms) and the global keywords (`EnableKeyword`, `DisableKeyword`, `IsKeywordEnabled`, `globalKeywords`, `enabledGlobalKeywords`) are stored and read back, sent to the world's global shader state (floats, integers, vectors, colors, matrices, textures, and vector and matrix arrays, which the world keeps in element order with a matrix column by column; not buffers).
  `SetGlobalVectorArray` and `SetGlobalMatrixArray` copy the array and refuse a null, empty or oversized (over 1023 elements) one, a component that is not finite, a name over 256 UTF-8 bytes and a property id that no name was registered for with `ArgumentNullException` or `ArgumentException`, and a loaded world takes the array before the stored copy changes, so a refusal by the world (its list of arrays of that kind is full) throws and leaves the stored array as it was; every `SetGlobalFloatArray` overload throws `NotSupportedException` naming itself, because the world and the host have no float array, and fail on any thread but the main thread.
  A direct global write keeps its place among the frame's recorded work: when a record is appended (a camera render, blit, copy, draw list, command buffer record and the like), the world first records a `SetGlobal` or `SetGlobalKeyword` for each global value or keyword written since the previous record, with the last value written, so a render sees the value a script set before it and not the one set after it.
  A write after the frame's last record is recorded after it, and the frame starts from the global state as it was before its first write, so a render never sees a value written after it.
  A command buffer's `SetGlobal*` values, arrays and keywords set the same globals when the buffer runs, and so do its `SetGlobalBuffer` and `SetGlobalConstantBuffer` (the world holds no GPU buffers yet), except a global texture set to a temporary render texture, which stays ordered work of its frame.
  Values set before a world is loaded are sent when it loads.
  `globalShaderHardwareTier`, `globalMaximumLOD` and `globalRenderPipeline` are stored, and `WarmupAllShaders` has no variants to compile.
  A player's plans register the shaders their script fields reference, the shaders its build always includes and every shader in its Resources folders (`DisunityHost.DeclareShader`) when the player starts, so `Shader.Find` and `Resources.Load<Shader>` return them before anything loads them and `new Material(shader)` accepts them.
  A planned shader has its declared name, `renderQueue` (the first sub-shader's `Queue` tag; Geometry, 2000, without one), `subshaderCount`, `passCount` (the passes of the first sub-shader), the names of those passes, which `Material.FindPass` and `Material.GetPassName` read, the first sub-shader's tags in declared order and the name of its fallback shader (empty for none), which `Material.GetTag` reads.
  A second declaration of the same shader that differs in queue, counts, a pass name, the tags or the fallback is noted as a difference and not applied.
  It also keeps the serialized `file` and `path_id` of its object, and the world's shader carries them so a host can read its programs; a shader made by name alone has no source.
  Every reference to one name is one object; a second declaration of a name that disagrees with the first keeps the first and is noted in the resource database's or the scene's differences.
  A shader whose object did not decode binds null in a field and throws `InvalidOperationException` naming the cause when loaded.
  There are no shader programs, so a shader nothing declared and an unset `maximumLOD` throw `NotSupportedException` for `passCount`, `subshaderCount` and `renderQueue` (the two built-in sprite shaders declare queue 3000), and so do `GetDependency`, `FindPassTagValue`, `FindSubshaderTagValue` and the `GetProperty...` members.
  `GlobalKeyword` works; `LocalKeyword` holds a name. `Shader.keywordSpace` lists the keywords the shader's plan declares, in order, and throws `NotSupportedException` for a shader whose keywords are unknown.
- `MaterialPropertyBlock`: Stores typed properties (the same `Set`, `Get`, `Has` and `Add` forms as `Material`) and `Clear`; a block given to `Renderer.SetPropertyBlock` for all materials is copied into the world as that renderer's property block, and one given for a material index below 64 as the block of that slot.
  `CopySHCoefficientArraysFrom` and `CopyProbeOcclusionArrayFrom` throw `NotSupportedException`.
  `SphericalHarmonicsL2` stores coefficients, and `AddAmbientLight`, `AddDirectionalLight` and `Evaluate` throw `NotSupportedException`.
- `Mesh`: An `Object` with an identity and no members; `MeshCollider.sharedMesh` holds one.
  The six primitive meshes (`Quad`, `Plane`, `Cube`, `Sphere`, `Capsule`, `Cylinder`) are built in managed code the first time `GameObject.CreatePrimitive` asks for one and shared by every object of that type; a game that destroys one gets a fresh mesh on the next call.
  Vertices carry normals, tangents and uvs from 0 to 1, and triangles wind clockwise seen from the front.
  The quad is 1 x 1 in XY facing -Z (4 vertices); the plane 10 x 10 in XZ facing up (121); the cube a unit cube with a normal per face (24); the sphere has radius 0.5 (425); the capsule and the cylinder have radius 0.5 and height 2 (450 and 150, the cylinder with flat caps).
  The sphere, capsule and cylinder use 24 segments, which is the engine's choice.
- `SystemInfo`: Processor, memory, operating system and device identity come from the host.
  `deviceType` is Desktop, `batteryLevel` is -1, `batteryStatus` is `Unknown`, and the audio, accelerometer, gyroscope, location and vibration support flags are false.
  Graphics values come from the device the host registered with `DisunityHost.SetGraphicsDevice`.
  With none, the engine reports the null device (`GraphicsDeviceType.Null`) and every capability, limit and format as absent.
  The format queries (`GetCompatibleFormat`, `GetGraphicsFormat`, `IsFormatSupported`, `GetRenderTextureSupportedMSAASampleCount`) answer from the registered device.
  A built player run by `play` reports the formats its offscreen renderer draws into (8-bit RGBA in sRGB and linear, R8, R16 float, RGBA16 float and RGBA32 float) as supported for rendering, sampling and blending, and no format for random writes, and `supportsShadows` and `supportsRawShadowDepthSampling` true, because its offscreen renderer reads a depth render texture through a comparison sampler (the player's request says so with `shadow_sampling`; the windowless device and a host that does not say it report both false).
  `GetGraphicsFormat(DefaultFormat.Video)` and `GetTiledRenderTargetStorageSize` on a tiled GPU throw `NotSupportedException`.
- `GraphicsSettings`, `RenderPipelineAsset`, `RenderPipelineGlobalSettings`, `RenderPipeline`: Project graphics settings held as static state with a new project's defaults: transparency sort mode and axis, default rendering layer mask, light and culling flags, shader modes and custom shaders, and light probe settings.
  The render pipeline assets are null until the host registers them with `DisunityHost.SetRenderPipeline`, or until a player's start builds them from its resource plan with `DisunityHost.ApplyRenderPipelines` before the first scene loads: the default asset (`defaultRenderPipeline`, also `renderPipelineAsset`), the asset of each quality level (`QualitySettings.renderPipeline`) and the global settings asset, registered under the pipeline type of the asset's `RenderPipelineAsset<TRenderPipeline>` base.
  `currentRenderPipeline` is the current quality level's asset when it has one, else the default, and `allConfiguredRenderPipelines` lists the default and every level's asset once each.
  An asset that cannot be built is logged by name with its cause and left null.
  Building an asset creates no renderer and draws nothing.
  Pipeline global settings and settings groups are looked up by pipeline type (`GetRenderPipelineSettings`, `TryGetRenderPipelineSettings`, `RegisterRenderPipelineSettings`, `UpdateGraphicsSettings`), and a missing group returns null or false.
  A group the host registered with `DisunityHost.RegisterPipelineSettings` wins; otherwise the lookup searches the `RenderPipelineGraphicsSettingsCollection` fields of the current pipeline's global settings asset, and the collections in the container objects those fields hold, up to three levels down (a pipeline package keeps its collections in a container).
  `TryGetCurrentRenderPipelineGlobalSettings` and `currentRenderPipelineGlobalSettings` answer with the asset registered for the pipeline type of the current pipeline asset's `RenderPipelineAsset<TRenderPipeline>` base, and `TrySetCurrentRenderPipelineGlobalSettings` registers one there; with no current pipeline, or an asset that names no pipeline type, they return false or null.
  `HasShaderDefine` returns false.
  `IRenderPipelineResources` is a settings group that holds a pipeline's resources, and `RenderPipelineGraphicsSettingsCollection` is a `[Serializable]` class holding the groups of a global settings asset in a `[SerializeReference]` list (`settingsList`).
  `RenderPipelineAsset` has a protected virtual `OnDisable` that a pipeline asset overrides and calls, and a protected abstract `CreatePipeline()` that returns the asset's `RenderPipeline`; a pipeline package's asset overrides it.
  `RenderPipeline` has a protected abstract `Render(ScriptableRenderContext, List<Camera>)` (the form the player's bundled pipeline package implements), a protected virtual `Render(ScriptableRenderContext, Camera[])` that calls the list form, a protected virtual `Dispose(bool)` and a public `Dispose()` that calls `Dispose(true)` once however often it is called, and `disposed`.
  `RenderPipeline` also has the protected static helpers a pipeline calls: `BeginContextRendering`, `EndContextRendering`, `BeginCameraRendering`, `EndCameraRendering`, `BeginFrameRendering` and `EndFrameRendering` raise the matching `RenderPipelineManager` event once per call; the host raises none of them.
  See "When the host renders" for when `Render` is called.
  On each `DisunityHost.Step`, the host follows `currentRenderPipeline` (the engine's choice): with an active asset and no pipeline for it, it calls the asset's `CreatePipeline()` and stores the result as `RenderPipelineManager.currentPipeline`; when the active asset changes or is cleared, that step disposes the old pipeline and the next step creates the new one; unloading the world disposes it.
  A `CreatePipeline` that throws is reported once as a script exception, leaves `currentPipeline` null, and is not retried while the asset stays active.
- `StencilState`: A struct of the stencil test: `enabled`, `readMask` and `writeMask` (255 by default), a comparison, pass, fail and z-fail operation for each face (`...Front`, `...Back`) and the `SetCompareFunction`, `SetPassOperation`, `SetFailOperation` and `SetZFailOperation` setters that set both faces.
  A new value is `StencilState.defaultValue`: test disabled, `CompareFunction.Always`, `StencilOp.Keep`.
  It has no constructor with arguments.
  It holds values; no draw uses it yet.
- `RenderQueueRange`: A struct with `lowerBound` and `upperBound` fields, equality, and `all` (0 to 5000), `opaque` (0 to 2500) and `transparent` (2501 to 5000).
  It holds values; no draw uses it yet.

## When the host renders

Once per `DisunityHost.Step`, after the frame's script phases (`Update`, `LateUpdate` and the coroutines they resume, which run inside the world's advance), the host calls the current pipeline's `Render(context, cameras)` (the engine's choice).
`cameras` holds the enabled cameras on active objects in ascending `depth`, cameras of equal depth in creation order; it is empty when no camera is enabled, and `Render` is still called.
The host raises no context event: `beginContextRendering` and `endContextRendering` fire where the pipeline calls `BeginContextRendering` and `EndContextRendering` (Old World's pipeline calls each once per `Render`).
With no current pipeline the host renders nothing and `Camera.Render` records a camera render as before.
A host that advances the world through the native scheduler (the Rust runtime's `advance`) calls the bridge's `RenderFrame` export after each advance, which is the same call (`DisunityHost.RenderFrame`); a bridge without the export renders nothing.

A `Camera.Render` call while a pipeline is current calls `Render(context, [that camera])` at once instead, outside the per-step call.
A camera rendered from inside a pipeline's `Render` throws `InvalidOperationException`.
The commands a pipeline executes and the records it makes through the context (`Cull`, `SetupCameraProperties`, `ExecuteCommandBuffer`) wait on the context's queue until `Submit()`, which sends them to the world's offscreen list in call order.
The host drops anything still queued when `Render` returns.

An exception that game code or a pipeline package throws out of the per-step `Render` is reported as a script exception once for each distinct exception (type, message and the top stack frame).
The next step calls `Render` again, so a fix shows at once.
When three consecutive steps fail with the same exception, the host stops calling that pipeline, logs an error that says so, and keeps the pipeline current and undisposed; `Camera.Render` then records camera renders as it does with no pipeline.
A new pipeline starts with clean counts.
A native error (`DisunityException`) fails the step.
The offscreen list is a record: the engine draws nothing in C#, and the host that executes the list draws.

## Graphics buffers

- `AdaptivePerformanceRenderSettings`: The static multipliers (1), biases (0) and skip flags (off) a render pipeline reads.
  The engine has no adaptive performance provider, so nothing changes them; scripts may set them.
- `GraphicsBuffer`: `GraphicsBuffer(target, count, stride)` and `GraphicsBuffer(target, usageFlags, count, stride)` (any combination of the ten targets), `target`, `usageFlags`, `name` (readable and settable after release), `IsValid()`, `count`, `stride`, `bufferHandle` (unique for each live buffer, never 0), `SetData(array, managedStart, bufferStart, count)`, `Release`, `Dispose`.
  The contents are the world's compute buffer for the buffer, made when it is first written, read or named by a batch draw, in the same way a `ComputeBuffer` holds its contents. No kernel binds a `GraphicsBuffer`, so `GetData` reads the contents without a GPU flush, and `Release` destroys the world buffer.
  `SetData` takes arrays of unmanaged elements whose size is a multiple of the stride, and the buffer index counts elements of the array's own type.
  Other targets throw `ArgumentException`.
  `SetData` also takes a whole array, a `List<T>` and a `NativeArray<T>` (whole or with offsets), and `GetData(array)` and `GetData(array, managedStart, bufferStart, count)` read the contents back.
- `UnityEngine.Rendering.BatchRendererGroup`: `BatchRendererGroup(callback, userContext)`, `RegisterMesh`, `UnregisterMesh`, `GetRegisteredMesh`, `RegisterMaterial`, `UnregisterMaterial`, `GetRegisteredMaterial`, `AddBatch` (with and without a buffer window), `RemoveBatch`, `GetConstantBufferMaxWindowSize` (65536), `Dispose`.
  `ScriptableRenderContext.Cull` calls the culling callback of every live group with the camera's culling planes, a camera view type and the culling mask, and `CreateShadowRendererList` calls it with the split's planes and a light view type. The engine reads the draw commands, ranges and visible instance indexes the callback wrote and frees its arrays. `CommandBuffer.DrawRendererList` then records each draw command as a batch draw with the list's pass tags (`ShadowCaster` for a shadow list) for every list of the camera that accepts it: a drawing list takes a command whose material's render queue is inside the list's queue range and whose draw range shares a bit with the list's rendering layer mask and does not cast shadows only, and a shadow list takes a command whose draw range casts shadows.
  The host also checks the draw range's `BatchFilterSettings.layer`: a drawing list requires that layer in both the camera culling mask and `FilteringSettings.layerMask`, and a shadow list requires it in the camera culling mask.
  A callback that throws, or a command that names what the group does not hold, is noted once and its batches are left out.
  IDs start at 1 for each group and 0 means none.
  `RemoveBatch` of batch ID 0 (`BatchID.Null`) does nothing; removing an ID the group already removed also does nothing, while an ID the group never handed out throws `ArgumentException` naming it.
  A callback that throws leaves out the draws of that one culling pass and is asked again at the next `Cull`; each distinct failure message is logged once.
  Registering the same object again returns its ID and counts the registration, and each `Unregister` takes one off.
  `GetRegistered...` returns `null` for an unknown ID.
  `AddBatch` copies the metadata and needs the handle of a live `GraphicsBuffer`.
  DOTS instance-data reads start at the batch window offset, and reads past the size of a shader's fixed instance-data array return zero.
- `BatchMeshID`, `BatchMaterialID`, `BatchID`: Opaque values with equality, ordering, hashing and a `Null` value.
- `Mesh`: An `Object` that holds CPU-side vertex data.
  The host does not draw meshes yet, but it holds their contents: a mesh takes a renderer identity (from 2^41 up, above the texture identities) when a `MeshFilter` holds it or when `RendererIdentity` is first asked (a recorded `CommandBuffer.DrawMesh` asks when the buffer runs), and its positions, normals, first uv set, colours, indices and triangle sub-meshes are stored in the world then and again once per frame, after `LateUpdate`, whenever its data changed since (a script that builds a mesh in many calls stores it once; `RecalculateNormals` and `RecalculateTangents` count as changes).
  Asking for the identity also stores a mesh the loaded world does not hold, such as one kept across an unloaded world, and a mesh changed since its last store, so the frame flush has nothing left to send for it; a store the host refuses throws, and the mesh then counts as not stored: every later ask tries it again and the frame flush does not repeat it.
  A frame flush that fails keeps the meshes it had not reached for the next flush and stores no mesh destroyed since it changed.
  The host's two mesh stores are not one transaction, so a refused attempt can leave the fixed mesh stored and its channels dropped until a store succeeds.
  `MeshFilter.sharedMesh` checks the filter and then stores an unpublished or edited mesh before it changes anything, so a refused store leaves the filter naming its old mesh.
  These guarantees cover what the world holds and the commands it records, not rendered pixels.
  The fixed-vertex store (position, normal, first uv, colour and the triangle sub-meshes) is unchanged: sub-meshes that are not triangle lists are reported and left out of it, and base vertices are applied to its indices.
  Beside it the host receives every channel the mesh holds (position, normal, tangent, colour and `uv` to `uv8` with the component count each was set with, as the engine's vertex attributes 0 to 11), all indices with the base vertex applied, and a range for every sub-mesh of any topology (triangles, quads, lines, line strip and points, an empty sub-mesh included, so range `i` is sub-mesh `i`).
  Edits to tangents and to any uv channel store the mesh again.
  A mesh that holds bone weights sends them as the blend weight and blend index channels (engine vertex attributes 12 and 13, four values per vertex, the bone indices as floats); a mesh without them sends neither. `bindposes` is kept on the managed mesh; a skinned renderer sends the bind pose of its root bone with its skin.
  `MeshCollider.sharedMesh` and `BatchRendererGroup.RegisterMesh` only hold the reference.
  Channels: `vertices`, `normals`, `tangents`, `colors`, `colors32`, `boneWeights` (empty or one `BoneWeight` per vertex, dropped when the vertex count changes), `bindposes` (one matrix per bone) and `uv` to `uv8` (uv channels 0 to 7), with array and `List` forms `SetVertices`, `SetNormals`, `SetTangents`, `SetColors` (`Color` and `Color32`), `SetUVs` (`Vector2`, `Vector3`, `Vector4`) and the matching `Get...` that clear the list first.
  Getters return copies, and a null array or list sets an empty channel.
  Colors are stored as `Color`; `colors32` converts.
  A uv channel remembers the component count of its last set (2, 3 or 4): reading with more components pads zeros and reading with fewer drops the rest.
  A channel is empty or as long as `vertexCount`, so a set with another length throws `ArgumentException` naming the channel, and the positions are set first.
  Setting `vertices` to a different count drops the other channels that no longer fit, and throws `InvalidOperationException` naming the sub-mesh if an index would fall outside the new count.
  Sub-meshes: a new mesh has one empty triangle sub-mesh.
  `subMeshCount` grows with empty sub-meshes or truncates.
  `SetTriangles` (array and `List`, with `calculateBounds` and `baseVertex` overloads) and `SetIndices` (with a `MeshTopology`) need whole primitives (3 for Triangles, 4 for Quads, 2 for Lines, 2 or more or none for LineStrip) and every index plus the base vertex inside `[0, vertexCount)`, otherwise `ArgumentException`; a sub-mesh outside `[0, subMeshCount)`, including `subMeshCount` itself, throws `ArgumentOutOfRangeException`.
  `triangles` returns every sub-mesh joined with base vertices applied (it throws `InvalidOperationException` when a sub-mesh is not a triangle list), and setting it replaces all sub-meshes with one.
  `GetIndices`, `GetTriangles`, `GetIndexStart` (the sum of earlier index counts), `GetIndexCount`, `GetBaseVertex` (all three return `uint`, as compiled game code expects; a negative base vertex reads as its two's complement) and `GetTopology` read them back; `GetIndices` and `GetTriangles` apply the base vertex unless told not to.
  `indexFormat` is `UInt16` by default, and with it an index above 65535 throws `ArgumentException` instead of being truncated.
  `bounds` is set explicitly, by `RecalculateBounds` (the box around every position; zero for an empty mesh), or by the `triangles` setter and by `SetTriangles` and `SetIndices` unless `calculateBounds` is false; setting `vertices` leaves it alone.
  `RecalculateNormals` area-weights the faces around each vertex by index, ignores sub-meshes that are not triangle lists and gives a vertex without a triangle (0, 0, 0); a quad in the XY plane wound clockwise as seen from -z gets normal (0, 0, -1).
  `RecalculateTangents` needs normals and `uv` (else `InvalidOperationException` naming what is missing) and gives each vertex the direction in which u grows, orthogonal to its normal, with w = -1 or 1 for the handedness; a vertex without usable uvs gets an arbitrary perpendicular and w = 1.
  `Clear()` and `Clear(bool)` empty everything (one empty sub-mesh remains) and zero the bounds.
  `UploadMeshData(true)` makes the mesh unreadable: reading or writing data throws `InvalidOperationException` ("mesh is not readable"), while `bounds`, `vertexCount`, `subMeshCount`, `indexFormat`, `GetIndexStart`, `GetIndexCount`, `GetBaseVertex` and `GetTopology` keep working.
  `Optimize`, `OptimizeIndexBuffers` and `OptimizeReorderVertexBuffer` keep the vertex and index order as set, so the mesh describes the same triangles in the order they were set; `MarkDynamic` leaves the data as it is.
  A Mesh asset of a player's resource plan builds as a readable mesh (the engine's choice: the player keeps every mesh readable) with the planned name, positions, normals, tangents, colors, uv channels, sub-meshes (topology and base vertex), `indexFormat` and `bounds`; `Resources.Load<Mesh>` and every `MeshFilter` that names the mesh return the one object.
- `MeshTopology`, `UnityEngine.Rendering.IndexFormat`: `MeshTopology` has Triangles (0), Quads (2), Lines (3), LineStrip (4) and Points (5); `IndexFormat` has UInt16 (0) and UInt32 (1).
  `Mesh` stores any topology and the renderer does not draw them yet.
- `MetadataValue`, `BatchCullingContext`, `BatchCullingOutput`, `BatchCullingOutputDrawCommands`, `BatchDrawCommand`, `BatchDrawRange`, `BatchFilterSettings`: Structs with the fields the game's culling callback reads and writes.
  `BatchFilterSettings` defaults to no shadow casting and no shadow receiving.

## Reading offscreen graphics from a host

A host that draws what scripts record reads one `GraphicsSnapshot` (`worldrunner_world_simulation::graphics`) for each frame.
It holds the offscreen work in call order (`Camera.Render` into a render texture, `Graphics.Blit`, `Graphics.CopyTexture` and `ComputeShader.Dispatch`), the cameras those renders name with their settings and pose, the mesh renderers those cameras and cullings drew, which are the renderers of the sets that each camera render and culling made when the script called it (`renderer_sets` and `record_sets`, as indices into `renderers`; a renderer whose object was inactive again when the snapshot was taken is still listed), the materials and shaders of the blits and renderers, every live render texture, the global shader state, and the compute shaders and compute buffers (contents included) that the dispatches name.
A texture a dispatch took from the global shader state is already resolved in its record.
Which renderers a camera render draws is fixed at the call, but their poses, materials and property blocks are read when the snapshot is taken, so an edit to a renderer's material between a camera render and the end of the frame also changes that render.
A culling (`Cull`, which a render pipeline makes inside `Camera.Render`) has a set in the same way, with its own culling mask, so the renderer list a pipeline draws from its result holds the renderers that were drawable when it culled.
A renderer that is drawable only after a record was made is in no set of it, and a record with no set draws nothing.
A skinned mesh renderer is in no set because skinned meshes are not drawn yet. The snapshot's `skinned_not_drawn` counts the enabled skinned renderers on active objects that the frame's camera renders and culls admit by layer, each once for the frame, and the player reports them as `SkinnedNotDrawn` among its skipped renderers.
Renderer views carry indexed generated geometry for world-space canvases and sprite renderers, with separate representations for gamma-encoded and linear colours.
Each batch draw carries its split visibility mask and flags along with its layer and renderer-list handle.

- A host whose world is in its own process calls `GraphicsSnapshot::take(&mut World)`.
- A host that runs on the engine image calls `DisunityHost::graphics_snapshot()`, and a GPU flush handler calls `GpuFlush::snapshot()`.
  Both call `worldrunner_disunity_ffi::graphics_snapshot::take_graphics_snapshot(world)`, which takes the snapshot from the image's own world as a `GraphicsSnapshot` value, including the materials, shaders and buffers named by the UI draws.
  Both drain the pending work, so a second call returns only work recorded after the first, and a frame with no work gives a snapshot with no records that still lists every live render texture, because the host gives back the render textures a snapshot omits.
  The take refuses a snapshot whose renderer sets or record sets name a renderer or set it does not list.
  The host should drop the snapshot before the world next advances, so the world changes its tables in place instead of copying a section the host still holds.

## Jobs and native containers

- `Unity.Jobs.IJob`, `IJobParallelFor`, `IJobFor`, `JobHandle`: `Run`, `Schedule`, `ScheduleParallel` and the by-reference forms run the job to completion on the calling thread, on a copy of the job data, in index order for the indexed jobs.
  Scheduling returns a handle that is already complete, so dependencies and batch sizes have no effect.
  `JobHandle.Complete`, `CompleteAll`, `ScheduleBatchedJobs` and `CombineDependencies` do no work.
  There are no worker threads: `JobsUtility.JobWorkerCount` is 0 and `ThreadIndex` is 0.
  `JobsUtility` lets a custom job producer register an execute function and schedule through it; reflection data not made by `CreateJobReflectionData` throws `InvalidOperationException`.
- `Unity.Burst.LowLevel.BurstCompilerService`: The engine loads no Burst library.
  `IsInitialized` is false, `LoadBurstLibrary` returns false, and Burst functions and jobs run as managed code.
- `Unity.Collections.NativeArray<T>`: Allocates unmanaged storage with `Allocator.Temp`, `TempJob`, `Persistent`, `AudioKernel` or `Domain`, and supports indexed access, `AsSpan`, `AsReadOnly`, `CopyFrom`, `CopyTo`, `Copy`, `ToArray`, `GetSubArray`, `Reinterpret`, enumeration and `Dispose`.
  There are no safety handles.
  An index out of range throws `IndexOutOfRangeException`, a negative length throws `ArgumentOutOfRangeException`, `Allocator.Invalid` and `Allocator.None` throw `ArgumentException` from the allocating constructors, and a second `Dispose`, or disposing a default array or an array over memory it does not own (a sub-array, or the view `Texture2D.GetRawTextureData<T>` returns), throws `InvalidOperationException`.
- `Unity.Collections.NativeSlice<T>`, `NativeArrayUnsafeUtility`, `NativeSliceUnsafeUtility`, `Unity.Collections.LowLevel.Unsafe.UnsafeUtility`: A slice reads, writes, copies and enumerates strided native memory, and a range outside its array throws `ArgumentOutOfRangeException`.
  `UnsafeUtility` allocates, frees, copies and compares memory and converts pointers; it does not check pointers, and `Malloc` with `Allocator.None` or an alignment that is not a power of two throws `ArgumentException`.
  `NativeLeakDetection.Mode` is stored and no leak check runs, so `CheckForLeaks` returns 0.

## Animation, curves and gradients

- `AnimationCurve`, `Keyframe`: Construction, keys sorted by time and copied on get and set, key access (an index out of range throws `IndexOutOfRangeException`) and editing (`AddKey`, `MoveKey`, `RemoveKey`, `ClearKeys`, `GetKeys`, `SetKeys`), `SmoothTangents`, `Constant`, `Linear`, `EaseInOut`, `CopyFrom`, `preWrapMode`, `postWrapMode` and `Evaluate`.
  Evaluation handles Hermite tangents, weighted segments, infinite-tangent steps, and Clamp, Loop and PingPong wrapping.
  `AddKey` and `MoveKey` return -1 and change nothing when another key is within the engine's time tolerance.
  `tangentMode` stores its integer value, and editor tangent tooling does not exist.
- `Gradient`, `GradientColorKey`, `GradientAlphaKey`: Up to eight color keys and eight alpha keys, sorted, with key times clamped to 0 through 1 and key arrays copied; `Evaluate`, `GetColorKeys`, `SetKeys` and the span forms work in Blend, Fixed and PerceptualBlend modes.
  Keys past eight are dropped with a warning.
  Color keys and evaluated RGB are sRGB.
  In Blend mode, `colorSpace` selects gamma-channel interpolation (the default) or linear-light interpolation using `Color.linear` and `Color.gamma`.
  Exact key times return the authored RGB without a conversion round trip.
  Alpha interpolates independently without color conversion.
  Fixed selects the next key, and PerceptualBlend uses Oklab, regardless of `colorSpace`.
- `Animator`, `RuntimeAnimatorController`, `AnimatorOverrideController`, `Avatar`, `AvatarMask`, `Motion`, `StateMachineBehaviour`: An attached animator plays script-built transform clips in the world.
  Assigning a script-built controller registers one state per clip, with the first as the default. `Play` selects a state by name or hash on layer 0 and accepts a normalized start time. `PlayInFixedTime` selects the same state at a time in seconds. Layer -1 selects layer 0 in `Play`, `PlayInFixedTime` and `HasState`, and the overloads without a layer pass -1; other layers are ignored with a warning. A refused command keeps the current state and time and warns naming the argument the caller passed, with the world's error after the colon, unless `logWarnings` is false. `HasState` reads the controller from the world and matches a short or full-path hash. `layerCount` reads 1 while an attached animator plays a controller with states and 0 for a name-only controller or none.
  If the world rejects an assignment, the animator keeps its current controller and parameter values. Assigning a name-only plan stops playback and loads its parameter defaults.
  Registration reads a snapshot of the clip or controller data. Editing a clip's curves, frame rate, wrap mode or name, or changing an override controller's overrides or base controller, takes effect when the clip or controller next registers: assigning the controller again, or registering the clip directly. Assigning the same controller reference again re-registers it when its data changed, without resetting its parameter values, and animators already playing keep the snapshot they started with until then. Override controllers keep the base controller's clip names as their state names while playing the effective clips.
  `speed` scales the playback rate, lives in the world for an attached animator and is copied by `Instantiate` with the controller. Disabling the animator holds its position. Current state and clip queries on layer 0 read the world.
  Layer and transition queries other than `layerCount` and `HasState` return defaults. Cross-fades, playback above layer 0 and parameter-driven transitions are unsupported.
  `parameters` and `GetParameter` return copies of the controller's parameter definitions, in controller order.
  Each animator initializes its own Float, Int, Bool and Trigger values from the controller's defaults when the controller or its override base changes.
  Animators using the same controller definitions share an index for parameter names and hashes.
  Getters and setters for Float, Int and Bool and the trigger set and reset commands accept names or signed hash IDs. A missing or mismatched parameter is ignored and logs a warning while `logWarnings` is set. The damped `SetFloat` overloads remain unsupported.
  `StringToHash` and the plain settings (`speed`, `cullingMode`, `updateMode`, `applyRootMotion` and the like) work.
  `Update`, `Rebind`, `StartPlayback`, `StartRecording`, `MatchTarget`, the IK members (`SetIKPosition`, `SetLookAtWeight` and the rest) and `SetBoneLocalRotation` throw `NotSupportedException`.
  A player's resource plan builds its animators with their planned settings and controller, and controllers with their clips (`animationClips`) and parameter definitions. A player scene plan holds the same controller assets, with each clip, base controller and parameter set planned before the asset that names it, and builds its animators from them the same way.
  `AnimatorOverrideController` inherits its base controller's parameter definitions and stores overrides for its clips. A planned override with no replacement keeps the original clip.
  Avatars are not planned as assets, so a planned animator's `avatar` is null; the importer reads the avatar of an animator to build the bones of the skinned renderers below it that name none (see `docs/unity-projects.md`).
  `StateMachineBehaviour` messages are never sent.
  No avatar exists, so `Avatar.isValid` is false.
- `AnimationClip`, `AnimationEvent`: A clip made by code stores `frameRate`, `wrapMode`, `localBounds`, `legacy`, events (kept in time order) and the curves set on it; `length` is the span of its curve keys.
  On registration, a script-built clip supplies local position, quaternion rotation and scale curves by relative transform path. Missing axes keep their current values before quaternion normalization.
  `SampleAnimation` throws `NotSupportedException`, and `SetCurve` on a clip that is not legacy logs an error and changes nothing.
  A player's resource or scene plan builds clips by name only, with no curves or events, and no playback fires events.

## UI

- `Canvas`: `renderMode` (screen space overlay, screen space camera, world space; a canvas set to screen space camera before it has a camera draws as an overlay, reports screen space camera, and renders through the camera once `worldCamera` is set or when a stored camera exists at the switch, with a plane distance of 100 unless it has one), `enabled`, `sortingOrder`, `scaleFactor` (the factor for the current screen; setting it fixes a constant factor), `planeDistance`, `worldCamera` (a ScreenSpaceCamera canvas rebinds its camera and keeps its plane distance; setting null there throws `NotSupportedException`; for the other modes the camera is stored as the event camera), `pixelPerfect` (on a screen-space canvas, each text moves so its first glyph starts on a whole screen pixel, as Unity's `Text` does; world-space canvases ignore it), `overrideSorting`, `sortingLayerID`, `targetDisplay`, `additionalShaderChannels` and `referencePixelsPerUnit` (stored on the native canvas; a zero or negative `referencePixelsPerUnit` or an unknown channel bit throws `DisunityException`), `sortingLayerName` (the registered name of `sortingLayerID`, empty for an unregistered id; setting an unregistered name keeps the layer and logs a warning once per name, and a scene plan's canvas may sit on any layer id), `isRootCanvas` and `rootCanvas` (the topmost enabled canvas on the chain of parents), `pixelRect` (the screen; in world space the world camera's pixels), `renderingDisplaySize` (the screen's width and height in every render mode, whatever rectangle the canvas's camera covers, as the engine's choice), static `ForceUpdateCanvases`, and the events `Canvas.WillRenderCanvases`, `willRenderCanvases` and `preWillRenderCanvases` (raised once per frame, `pre` first, after every `LateUpdate` and before `WaitForEndOfFrame` coroutines resume; a throwing handler is reported as a script exception and the rest still run), with `OnRectTransformDimensionsChange` sent before `preWillRenderCanvases` and again after `willRenderCanvases`, so a layout script marks itself dirty before the canvas update rebuilds it and a size changed by a handler of that update reaches its scripts in the same frame (a size changed during the second comparison waits for the first of the next frame) A canvas inside another canvas is nested: it is laid out as a rectangle of its parent and drawn in its root canvas's mode, whatever its own `renderMode`. A nested canvas with `overrideSorting` off inherits its nearest canvas parent's effective sorting layer and order, and its graphics draw in hierarchy order with that canvas; with `overrideSorting` on, it uses its own layer and order.
  A screen-space canvas whose parent has no canvas fills the screen and ignores the parent's transform.
  `renderOrder` is the zero-based painter rank of an active, visible root canvas in layer, sorting order and hierarchy order; a disabled, inactive or camera-hidden root reports -1. Nested canvases share the root rank; `CanvasRenderer.absoluteDepth` orders graphics within a root at equal sorting keys.
  The `renderMode` and `worldCamera` getters follow the root canvas for managed raycasters. `worldCamera` resolves the assigned Camera component even when its GameObject has multiple cameras.
  A screen-space camera canvas places its root on the camera plane, at the scale its layout draws, before canvas callbacks, so a rectangle's world corners project through the canvas camera to the pixels where it is drawn. Screen-point conversions in `RectTransformUtility` use the actual camera canvas layout, including its projection scale.
  A game shader that draws a camera canvas graphic gets the inputs of that canvas camera: the object-to-world matrix scales the pixel-mapped vertices by the canvas plane's world size of a pixel (`2 * orthographic size / screen height`) and the projection gives one world unit that many pixels, so a shader that multiplies the world scale of the canvas root (which the game read from its transform) by the pixels per world unit, as signed distance field text does, gets the glyph's size in pixels.
  If a ScreenSpaceCamera canvas's assigned Camera component is retired, the canvas stays in camera mode with its plane distance and the root keeps its last camera-driven transform pose. Layout and extraction have no camera until `worldCamera` is explicitly rebound. Sorting, scale, plane-distance and other canvas property writes continue to target that canvas while its camera is unavailable; setting `worldCamera` to null is rejected. Other Camera components on the same GameObject and canvases bound to them are unaffected.
  A canvas added at run time (`AddComponent<Canvas>()`) starts in world space and takes its place from the objects above it; a game that adds a canvas to a widget it has positioned in the world and sets only the sorting order gets a canvas drawn at that place, through the camera in `worldCamera` (the engine's choice, taken from the original game's behaviour: its widgets sit at their cities).
  A canvas loaded from a scene or prefab keeps its serialized `renderMode`, and `Instantiate` copies it.
  A script that wants an overlay sets `renderMode` itself.
  A frame presents one camera, so a screen space camera canvas (and any canvas nested in one) is drawn over that camera's picture at the screen pixels its own camera puts it at, after the world and whatever the presented camera's culling mask, as the engine's choice; with no presented camera its text keeps its world points.
- `CanvasGroup`: A native component and a `Behaviour`, not a `MonoBehaviour`, so a search for scripts does not find it.
  `alpha` (clamped to 0 through 1; NaN throws `DisunityException`), `interactable`, `blocksRaycasts`, `ignoreParentGroups` and `enabled` are stored in the native group, so a clone has its own.
  One group per object.
  Drawn UI text is multiplied by the `alpha` of every enabled group on its object and above, stopping at a group with `ignoreParentGroups`.
  CanvasRenderer graphics also use that inherited alpha. The engine sends no UI pointer events, so `interactable` and `blocksRaycasts` are stored and only `IsRaycastLocationValid` (which returns `blocksRaycasts`) reads them.
- `CanvasRenderer`: A native component and a `Component`, not a `Behaviour`.
  Its color, alpha, `cull`, `cullTransparentMesh`, `hasPopInstruction`, rect clipping (`EnableRectClipping`, `DisableRectClipping`, `hasRectClipping`), `clippingSoftness`, mesh, textures, `materialCount` and `popMaterialCount` are stored in the native renderer, so a clone has its own.
  `SetColor` and `SetAlpha` are separate; `SetAlpha(NaN)` throws `DisunityException` and any other alpha is kept as given.
  `GetInheritedAlpha` is the renderer's alpha times the `alpha` of every enabled `CanvasGroup` on its object and above, stopping at a group with `ignoreParentGroups`.
  `SetMesh`, `SetTexture`, `SetAlphaTexture`, `SetMaterial` and `SetPopMaterial` store instance ids, and `SetMaterial` at slot 0 also sends the material's world material (none for a null or destroyed material), which the UI presentation carries to each draw of the renderer; `GetMesh`, `GetMaterial` and `GetPopMaterial` return the object that was set while it is alive (null after it is destroyed or collected).
  `materialCount` and `popMaterialCount` are 0 through 8 and a larger count throws `ArgumentOutOfRangeException`; `SetMaterial(material, index)` needs the index below the count, lowering the count drops the later materials, and `SetMaterial(material, texture)` sets material 0, the count 1 and the main texture.
  `SetSecondaryTextureCount(count)` (negative throws `ArgumentOutOfRangeException`) and `SetSecondaryTexture(index, name, texture)` (the texture is a `Texture2D`; an index outside the count throws `ArgumentOutOfRangeException`) store named secondary texture slots in managed memory; a clone copies them, lowering the count drops the later slots, and nothing reads them yet.
  `Clear` drops the mesh and the geometry drawn from it and keeps the materials, the textures, the secondary textures and the color (the engine's choice), so a graphic that clears its renderer and sends a new mesh draws with the texture it set before.
  `absoluteDepth` and `relativeDepth` are -1 when the renderer is outside an active canvas or its root canvas is hidden by an unavailable or inactive camera. Otherwise they report hierarchy painter depth even though the engine does not batch UI; `hasMoved` is false, `onRequestRebuild` accepts handlers and nothing raises it.
  `SplitUIVertexStreams`, `CreateUIVertexStream` and `AddUIVertexStream` are plain conversions between a `List<UIVertex>` and separate channel lists (Split gives each vertex its own entry and indices 0 through n-1).
  `SetMesh` sends sub-mesh 0 of the mesh to the native renderer (each vertex's position, the four components of its first texture coordinate set, the four of its second set and its color, white when the mesh has no colors and zeros for a texture coordinate set the mesh does not have, and the triangle indices with the base vertex applied; a null mesh clears it, a sub-mesh that is not a triangle list sends no indices, and the native side rejects an index past the vertices).
  `SetTexture` and `SetMaterial(material, texture)` record the renderer identity of a `Texture2D` that has pixels, which also stores its bytes for the host; with no texture the material's main texture is used when it is a `Texture2D`, and no texture at all draws plain color.
  A `RenderTexture` records the id of its render texture in the world (a kind of texture the native renderer distinguishes from a stored image), so the quads sample what the cameras and command buffers that draw into it have written. A window and a screen capture of `play` show that content over the scene, bottom row at the bottom, the frame's own offscreen work running first in the same submission; a texture nothing has drawn yet is transparent, the player names it once, and a destroyed or unsampleable one (multisampled, depth or stencil, not 2D) is left out and named once with the reason. A `RenderTexture` that is already destroyed when it is set draws plain color.
  Any other texture (a cube, 3D or array texture, a texture of no size, or a one-texel `Alpha8` texture, the placeholder atlas of a dynamic font that has drawn no glyph, which the engine's choice treats as holding no shapes) has no texels for the frame, so the quads that sample it are left out and the frame names the texture once.
  The presentation draws the mesh as quads: two triangles that share two vertices and whose four vertices carry the texture coordinates of an upright or flipped rectangle (the usual UI quad, triangles 0 1 2 and 2 3 0, in either winding) make one quad, tinted by the renderer color times the first vertex's color times the inherited alpha, and drawn on the canvas's sorting layer and order, in hierarchy order within equal keys (depth first, siblings in the order the native world lists them, which is creation order and does not follow `SetSiblingIndex`).
  Triangles that make no such quad (filled or sliced shapes with slanted coordinates, rotated texture coordinates) are left out and counted once per renderer on stderr.
  A culled renderer, an inactive object, an object under a disabled canvas, a zero inherited alpha and a world-space canvas the camera's culling mask leaves out draw nothing.
  Graphics draw under the engine's own `Text` of the same sorting key.
  A renderer with rect clipping on drops the quads outside its clip rectangle and cuts the quads across its edge, scaling the texture rectangle in proportion and blending the other texture coordinate components of the kept corners in the same way.
  The rectangle is measured in the space of the renderer's root canvas (the topmost canvas above it), as `RectMask2D` supplies it; a quad that is not axis aligned in that space is kept whole, and a rectangle that is not finite clips nothing.
  Softness and masks are not applied.
  A graphic whose slot 0 material has a shader with a source of the game's own (any shader except `UI/Default`), or is a `UI/Default` material that uses the stencil (`_StencilComp` other than Always, or `_StencilOp` other than Keep with a `_StencilWriteMask` other than 0; an unset property holds the default material's value), is drawn by a program in the player: the consecutive draws that name a material and share a clip rectangle form a run, the shader draws each run at its true screen position into a screen-sized scratch texture, then the run rectangle is copied into its packed layer-atlas slot; the overlay shows the atlas slot where the run's first draw sorts, between the engine's own draws. The shader reads the draw's image as `_MainTex` when the image is one the managed engine stored, or a render texture. A draw whose render texture is missing or unavailable is left out and the texture named once with the reason. A draw over a render texture no frame has written yet stays in, the texture is named once, and it samples as transparent until a frame draws it. A `UI/Default` draws with the program in the player's data, or with the engine's own, which looks as the engine's overlay does and takes its stencil, colour mask and `_UseUIAlphaClip` from the material. Every material span gets `_ClipRect` as `[xmin, ymin, xmax, ymax]` in lower-left viewport pixels, the same space as its mesh vertices. The bounds cover the whole viewport when no UI clip is set. The shader reads the vertex colour and both texture coordinate sets (four components each, as the game's mesh set them, per corner) as a canvas mesh gives them. A pass that blends by source alpha and its complement composites as source over the draws under it; other blends are drawn as the pass states them into a transparent layer and then composited as source over. A run is left out only when its size cannot be had on the device (a side beyond the texture limit, or a layer texture already full at that limit) and is named once on stderr as `UI material <id> (shader <name>) is left out: its run of <w>x<h> pixels does not fit the layer atlas, which grows to at most <n> pixels a side`. The live 2D frame of a 2D game has no offscreen frame to draw a shader in, so it leaves such a graphic out.
  Every other graphic draws with the engine's own look: one whose `UI/Default` material leaves the stencil alone, or whose other shader has no source. The material's colour is not read, and engine-drawn `Text` under a mask is not clipped.
  In authored camera rendering, `Cull` includes eligible leaves under an effective world-space canvas on the leaf's GameObject layer, independently of `Canvas.worldCamera`. `CreateRendererList` selects and sorts those leaves using ordinary layer, queue and `LightMode` rules. Sorting uses the nearest enabled canvas with `overrideSorting`, or the root canvas. `DrawRendererList` draws the indexed triangles using the live slot 0 material, interpolated vertex colour, UV0 and UV1, and the shader's depth and stencil state on the bound attachments. These draws do not cast shadows or enter the screen UI overlay.
  On this authored route an explicit `Texture2D` or `RenderTexture` from `SetTexture` or `SetMaterial(material, texture)` overrides `_MainTex` for that draw only. With no override, the live material supplies the texture. Screen-only suppression for colour-masked graphics and one-texel Alpha8 placeholders does not change the authored texture. A root-space clip maps to a leaf-local XY `_ClipRect` (`xmin, ymin, xmax, ymax`); a clip that cannot be represented by that axis-aligned vector skips the draw with a diagnostic. Clip softness, alpha and secondary texture slots, extra submeshes, and automatic mask-pop scheduling are unsupported on this route.
  A script's `[RequireComponent(typeof(CanvasRenderer))]` makes `AddComponent` add the renderer first.
- `DrivenRectTransformTracker`: `Add` (throws `ArgumentNullException` for a null rectangle), `Clear`, `StartRecordingUndo` and `StopRecordingUndo`.
  Driving only marks rectangle properties as script-controlled in an editor.
  The engine has no editor, so the tracker keeps nothing and every member returns without effect.
- `DrivenTransformProperties`: The flags enum with its single and combined members.
- `RectTransform`: `anchorMin`, `anchorMax`, `pivot`, `sizeDelta`, `anchoredPosition`, `rect` (computed for the current screen size; every RectTransform has one, including one that is inactive or under no canvas, which takes its size from its own values and any parent rectangle), `offsetMin`, `offsetMax` (setting one keeps the other corner), `anchoredPosition3D` (z is the local z), `GetLocalCorners` and `GetWorldCorners` (bottom left, top left, top right, bottom right; a null or short array throws `ArgumentException`; world corners use the transform's `localToWorldMatrix`, which does not include the position the native layout derives from the anchors), `SetSizeWithCurrentAnchors`, `SetInsetAndSizeFromParentEdge`, the nested enums `Edge` and `Axis`, and `sendChildDimensionsChange` (stored per rectangle; nothing reads it).
  The `ReapplyDrivenProperties` delegate and the static `reapplyDrivenProperties` event exist; nothing raises it, since only an editor or a property-driving animation would.
  A rectangle whose parent is a rectangle is placed by its anchors, pivot, anchored position and the parent's size, as the layout draws it: its `localPosition` x and y, `position`, `localToWorldMatrix` and world corners follow those values, setting `localPosition` or `position` sets the anchored position that puts it there (z, rotation and scale are kept as stored), and `SetParent` with the world position kept places it again under the new parent. A root canvas keeps its stored position.
  `localToWorldMatrix` and `lossyScale` reuse a composed pose until the local transform, parent pose or relevant layout inputs change. Same-frame native and managed writes are visible on the next read.
- `RectTransformUtility`: `ScreenPointToRay`, `ScreenPointToWorldPointInRectangle`, `ScreenPointToLocalPointInRectangle`, `RectangleContainsScreenPoint` (with and without the `Vector4` offset, which shrinks the rectangle from the left, bottom, right and top), `WorldToScreenPoint`, `FlipLayoutOnAxis`, `FlipLayoutAxes`, `PixelAdjustPoint` and `PixelAdjustRect` (return their input unchanged).
  With a null camera the ray starts at (x, y, -100) and runs along +z, which is the engine's choice.
  Screen-point conversions use the camera canvas layout when available and the rectangle's world transform otherwise. If the transformed X and Y axes collapse to a line or a point, the rectangle cannot be hit. A zero Z scale alone leaves the rectangle hittable. `ScreenPointToLocalPointInRectangle` can return a point outside the rectangle; `RectangleContainsScreenPoint` checks the bounds.
- `UIVertex`: The fields `position`, `normal`, `tangent`, `color` (`Color32`), `uv0` through `uv3`, and `simpleVert` (a read-only static field, as game code reads it: white, normal (0, 0, -1), tangent (1, 0, 0, -1))
- `UnityEngine.Pool`: `IObjectPool<T>`, `ObjectPool<T>` (all seven constructor parameters; `Get`, `Get(out PooledObject<T>)`, `Release`, `Clear`, `Dispose`, `CountAll`, `CountActive`, `CountInactive`; releasing an element already in the pool with collection checks throws `InvalidOperationException`; an element released beyond `maxSize` goes to `actionOnDestroy` and stops counting; a `maxSize` of zero or less throws `ArgumentException`), `PooledObject<T>`, `LinkedPool<T>`, `GenericPool<T>`, `UnsafeGenericPool<T>`, `CollectionPool<TCollection, TItem>` (clears on release), `ListPool<T>`, `HashSetPool<T>` and `DictionaryPool<TKey, TValue>`.
  Pools belong to the main thread and take no locks, which is the engine's choice.
- `TextGenerator`: The constructors (default and with an initial capacity; a negative capacity throws `ArgumentOutOfRangeException`), `Populate`, `PopulateWithErrors`, `Invalidate`, `GetPreferredWidth`, `GetPreferredHeight`, `rectExtents`, `vertexCount`, `characterCount`, `characterCountVisible`, `lineCount`, `fontSizeUsedForBestFit`, `verts`, `characters`, `lines`, `GetVerticesArray`, `GetCharactersArray`, `GetLinesArray`, with `TextGenerationSettings` (every field; equal when every field is), `UICharInfo` and `UILineInfo`.
  `Populate` lays text out from the glyph metrics of the settings' font and draws the glyphs into that font's atlas (see `Font` below). Lengths are pixels at `scaleFactor` (`generationExtents` is multiplied by it, and the pixel size is `fontSize * scaleFactor`, rounded, with `Font.fontSize` when `fontSize` is 0), measured from the pivot with y growing upward. Each glyph with ink is four vertices, top left, top right, bottom right, bottom left, with `uv0` in the atlas (`v` grows upward); glyphs without ink (a space in a real font) have a `UICharInfo` and no quad. Lines break at a newline and, with `horizontalOverflow` `Wrap`, at the last space that is not the first character of the line, or before the character that does not fit; the break consumes the space. `\r` is skipped, `\t` advances four spaces, and a character the font lacks takes no advance. Non-empty text adds a final zero-width `UICharInfo` at the pen position after the last line; it is included in `characterCount` and `characters`, but not `characterCountVisible`. Line step is the font's line height at the size times `lineSpacing`, rounded; `textAnchor` places the block and each line in the extents; `verticalOverflow` `Truncate` drops the lines that pass the bottom unless `generateOutOfBounds` is set (`characterCountVisible` counts the characters before the first dropped line). `Populate` returns false for no font, a font with no file or no world, and `PopulateWithErrors` logs that once per font. An unchanged text, settings value and atlas return the earlier result. `GetPreferredWidth` lays the text out unwrapped and `GetPreferredHeight` at the extents' width, without touching the atlas or the result. With `richText` the tags `<b>`, `<i>`, `<size=N>` (pixels before `scaleFactor`) and `<color=VALUE>` (a hex colour or a name that `ColorUtility` reads; without alpha it keeps the text colour's alpha) and their closing tags are read and are not characters; any other tag, a tag with a bad value, and a tag with no partner draw as written. Bold and italic draw the regular face, so they change only the atlas key. A line is as tall as its largest size and its glyphs share one baseline. `resizeTextForBestFit` searches the integer sizes from `resizeTextMinSize` (at least 1) to `resizeTextMaxSize` (at least the minimum) by their metrics for the largest at which the text, wrapped, has no line wider than the extents and is no taller than them, and uses the minimum when none fits; `fontSizeUsedForBestFit` is that size before `scaleFactor`, the final layout uses the settings' overflow modes, and the preferred sizes ignore best fit. With `alignByGeometry` a line sits by its ink, from the left edge of its first glyph with ink to the right edge of its last, rather than by its advances. Kerning comes from the face's `kern` table (the same pairs `FontEngine.GetGlyphPairAdjustmentTable` reads): the pair adjustment, rounded to whole pixels, is added between two glyphs of one size that follow each other on a line, and a new line starts with none. Pairs are asked once per size and kept until the world changes.
  The engine lays out no generated text yet: empty text gives an empty result, and any other text makes `Populate`, `PopulateWithErrors`, `GetPreferredWidth` and `GetPreferredHeight` throw `NotSupportedException` naming the member.
- `UnityEngine.UI.Text`: `text`, `fontSize`, `font`, `color`, `alignment`, `lineSpacing`, `horizontalOverflow`, `verticalOverflow`, `supportRichText`; `fontStyle` Normal only and `resizeTextForBestFit` off only (the native world rejects the whole style write with `DisunityException` otherwise).
  `Font.material` is a copy of the default UI material named after the font, made on first use and replaceable. Its main texture is the font's glyph atlas, an `Alpha8` texture of 256 by 256 texels that doubles up to 4096 when glyphs no longer fit; until a glyph is drawn it has no main texture. A material the game set keeps its own texture.
  `Font.dynamic` is true for a font that holds its font file, whether the host registered it or a player stored it, because the engine draws that font's glyphs on demand from the file; a font with no file (a player font with an empty file) has only imported glyph data and reports false. UI Text reads it while it builds its generation settings.
  Fonts are TrueType files registered by the host with `DisunityHost.RegisterFont`; there is no built-in font.
  `Font` is a handle that keeps the file data it was registered with, which `FontEngine.LoadFontFace(Font)` loads a face from, and has the static event `textureRebuilt` (`Action<Font>`), which is raised once at the end of a call that replaced the font's atlas texture (the atlas grew, or the font got a new face in a new world; the first atlas of a font is not a rebuild).
  A dynamic `Font` has `fontSize` (16), `ascent` and `lineHeight` at that size, `fontNames` (its name; not settable), `HasCharacter`, `GetCharacterInfo`, `RequestCharactersInTexture` and `characterInfo` (the requested characters in the atlas; not settable). `CharacterInfo` carries the rounded advance, the ink box (`minX`, `maxX`, `minY`, `maxY`) and the four atlas UVs, which run from the bottom row up. Each character is drawn at the requested pixel size; bold and italic draw the regular face (the engine simulates no weight), with their own atlas entries. A font with no file, or with no world loaded, answers `false`, zero and an empty list.

`UnityEngine.TextCore` and `UnityEngine.TextCore.LowLevel` hold the data types a font asset stores: `FaceInfo`, `Glyph`, `GlyphRect`, `GlyphMetrics`, `GlyphValueRecord` (addable and comparable), `GlyphAdjustmentRecord`, `GlyphPairAdjustmentRecord`, `GlyphAnchorPoint`, `MarkPositionAdjustment`, `MarkToBaseAdjustmentRecord`, `MarkToMarkAdjustmentRecord` and `LigatureSubstitutionRecord`.
Their serialized fields use the names a player stores them under, so a font asset's data loads into them.

`UnityEngine.TextCore.LowLevel.FontEngine` loads one font face at a time and draws glyphs into an `Alpha8` or `R8` atlas texture.
The face, its measurements and the glyph drawing live in the world simulation; the managed class validates arguments, moves bytes and records, packs rectangles and writes the atlas.
`LoadFontFace` takes bytes, a file path, or a `Font` that has its file data (a `Font` made by `DisunityHost.RegisterFont` has it; a font without data stays unusable and returns `Invalid_File_Format`), at a point size (16 when none is given) and a face index; a file that cannot be read is `Invalid_File_Path`, bytes that are not a usable font are `Invalid_File_Format`, a size that is not positive and finite is `Invalid_Pixel_Size`, and a load with no world is `Invalid_Library`.
The family-and-style overloads return `Invalid_File_Format` because the engine has no system fonts, and `GetSystemFontNames`, `GetSystemFontReferences` and `TryGetSystemFontReference` find none.
Loading replaces the current face, `UnloadFontFace` and `UnloadAllFontFaces` drop it, and a face is gone when its world is.
`SetFaceSize` changes the point size, and `GetFaceInfo` reports the font's measurements in pixels at that size (scale 1): the family and style names from the name table (empty when absent), ascent, descent and line height from `hhea`, cap and mean lines from `OS/2` or 0.7 and 0.5 em, underline, strikethrough, superscript and subscript from `post` and `OS/2` or the engine's fallbacks, and the tab width as the advance of a space.
`GetGlyphIndex` is 0 for a code point the font does not map; the `TryGetGlyph` queries return the glyph with its metrics (size, bearings, advance) and an empty rectangle.
`TryAddGlyphToTexture` and both `TryAddGlyphsToTexture` overloads take a rectangle the size of the glyph rounded up plus the padding on each side from the caller's free list by the packing mode (maximal rectangles; the five modes score the candidate free rectangles), move it to the used list, set the glyph's `glyphRect` to that rectangle without the padding (the place of the glyph's own pixels, as a font asset stores it, since text adds the padding back around it), draw the glyph into the texture (coverage for the `SMOOTH` and `RASTER` modes; a signed distance field for the `SDF` modes, 0.5 at the outline edge and spread over the padding, computed by 8SSEDT on a 4 times oversampled bitmap) and call `Apply`; after a batch the atlas texture records the spread of the distance fields drawn into it (the padding, at least 1) or zero for coverage, which `ResetAtlasTexture` also clears.
A glyph with no outline gets an empty rectangle and takes no space.
Glyphs that do not fit are not added: the list overload moves the added glyphs to the added list and leaves the rest.
A texture that is not `Alpha8` or `R8`, and the `COLOR` modes, throw `NotSupportedException`; an SDF rectangle larger than 256 pixels a side is not drawn.
`ResetAtlasTexture` clears the texture to zero.
`GetGlyphPairAdjustmentTable` and `GetPairAdjustmentRecords` (the same for a list of glyph indexes) use the shared [horizontal pair positioning subset](../dev-docs/simulation/ui.md#text-contract): GPOS `kern` PairPos formats 1/2 and type-9 extensions, selecting DFLT or latn default-language lookups, applying only ValueRecord1.XAdvance.
Legacy horizontal non-variable `kern` is used only when GPOS has no `kern` feature; the tables are never summed, and a GPOS miss does not enable legacy fallback.
`GetMarkToBaseAdjustmentRecords`, `GetMarkToMarkAdjustmentRecords` and `GetLigatureSubstitutionRecords` return no records, for one glyph or a list, since the engine reads no `GPOS` mark or `GSUB` ligature tables (the engine's choice).
`FaceInfo.pointSize` is a float, as a player's font assets store it.
`FontReference` is the installed-font record.
Members TextMesh Pro reaches through `InternalsVisibleTo` are public here so the module facade forwards them; a member a player reports missing is added with the reported signature.

Text covers printable ASCII with line breaks and kerning.
Font size is pixels per em.
Wrap breaks at word boundaries, splitting words wider than the line, and Truncate drops lines that don't fit; glyphs are never clipped.
Rich text is on by default, as in Unity, and markup is rejected while it is on because it isn't rendered.
A `CanvasScaler`'s scale-with-screen-size settings are applied by the host with `DisunityHost.ScaleWithScreenSize`; the component itself, `Image`, `Button`, layout groups and the EventSystem are not implemented.

## Assets, web requests, JSON and command buffers

Some of these types work (`Resources`, `TextAsset`, `JsonUtility`, the upload and download handler objects).
The others exist so that game code which references them loads, and where the engine does not do the work yet the member throws `NotSupportedException` naming itself.

- `Resources`: `Load`, `Load<T>`, `LoadAll`, `LoadAsync`, `UnloadAsset`, `UnloadUnusedAssets`, `FindObjectsOfTypeAll`, `InstanceIDToObject`, `EntityIdToObject`, `InstanceIDIsValid` and `EntityIdIsValid`.
  Loads read the assets in the player's `Resources` folders by path without the extension, matched without regard to case, and return null or an empty array when nothing matches or the game has no player resources.
  A player's resources build `TextAsset`, `Texture2D`, `Sprite`, `SpriteAtlas`, `ScriptableObject` and `GameObject` assets; asking for an entry of any other class throws `NotSupportedException` naming the path and class.
  A `GameObject` is a prefab: `Resources.Load`, `Load<GameObject>`, `LoadAll<GameObject>` and `LoadAsync` return its root template, an inactive object with its children that belongs to no scene, is skipped by searches and never wakes, and loading the same path again returns the same object.
  `Object.Instantiate` clones it into the active scene, active when the prefab's root is active, and the clone's `Awake`, `OnEnable` and `Start` run as for any instantiated object; fields that pointed into the prefab point into the clone.
  Asking for a component type of a prefab (`Resources.Load<SomeScript>`) returns the root's component of that type, or null when it has none (the engine's choice).
  A prefab that did not plan throws `InvalidOperationException` naming the prefab and the planning error.
  Prefabs reference materials and meshes as null, since those are not built yet.
  Loading from another thread throws `InvalidOperationException`.
  A loaded asset stays loaded for the world's lifetime, so `UnloadAsset` only checks its argument (null throws `ArgumentNullException`) and unloads nothing, and `UnloadUnusedAssets` completes on the next frame.
  `LoadAsync` completes on the next frame, and reading `ResourceRequest.asset` earlier loads at once.
  `FindObjectsOfTypeAll` lists the scene's game objects and components, inactive ones included, and throws `NotSupportedException` for `Object` or any type that could include an asset.
  `GetBuiltinResource` throws `NotSupportedException`, since the engine has no built-in resources.
- `TextAsset`: `text`, `bytes`, `dataSize`, `ToString`, and `new TextAsset(string)`.
  `text` decodes a UTF-32, UTF-8 or UTF-16 byte order mark and otherwise reads UTF-8.
- `InstantiateAsync`, `AsyncInstantiateOperation`, `InstantiateParameters`: `Object.InstantiateAsync` with a count, parent, positions and rotations, or `InstantiateParameters`.
  The clones are made on the main thread in the first frame after the call (at once when no world is loaded).
  `isDone`, `completed`, `Result`, `WaitForCompletion` (makes the clones at once), `Cancel` and `await` work.
  If making the clones fails, the exception is logged and `Result` stays null.
  A world-space clone under a parent and a valid `scene` throw `NotSupportedException`; positions and rotations with a different length from the count throw `ArgumentException`.
- `AssetBundle`: The type exists.
  `LoadFromFile` and every instance member (`LoadAsset`, `LoadAssetWithSubAssets`, `LoadAllAssets`, `GetAllAssetNames`, `Unload`) throw `NotSupportedException`: asset bundles are not loaded yet.
- `UnityEngine.Networking.UnityWebRequest`: The request object model: `UnityWebRequest(url, method)`, `Get`, `EscapeURL` (form encoding, a space becomes `+`), `uri`, `method`, `SetRequestHeader`, `downloadHandler`, `uploadHandler`, `Dispose`, and before any send `isDone` (false), `responseCode` (0), `result` (`InProgress`) and `GetResponseHeaders()` (null).
  A URL must be absolute and have a scheme, or the constructor throws `ArgumentException`.
  A request is never sent, so `Abort` has no transfer to stop.
  `SendWebRequest` throws `NotSupportedException`: the engine makes no web requests yet.
- `DownloadHandler`, `DownloadHandlerBuffer`, `DownloadHandlerTexture`, `UnityWebRequestTexture`: `data`, `text` and `texture` are null because no content arrives.
  `DownloadHandler` has a `protected virtual CompleteContent()` with an empty body for a handler to override; it is never called because no content arrives.
  `UnityWebRequestTexture.GetTexture` returns a GET request with a texture handler.
- `DownloadHandlerScript`: A `DownloadHandler` a game derives from.
  Both constructors (no arguments, or a preallocated buffer, which a null buffer rejects with `ArgumentNullException`) work.
  No response arrives, so no callback runs; the base `ReceiveData` and `ReceiveContentLengthHeader` throw `NotSupportedException` naming themselves.
- `UploadHandler`, `UploadHandlerRaw`: `UploadHandlerRaw(bytes)` keeps a copy of the bytes in `data`; `contentType` starts null and can be set.
- `JsonUtility`: `ToJson(object)` and `FromJson<T>(string)`.
  Both use the fields a scene load binds: public and `[SerializeField]` instance fields, not `readonly` or `[NonSerialized]`.
  The JSON is compact, base class fields first.
  Numbers, `bool`, `string` (null as `""`), enums (as integers), arrays and `List<T>` (null as `[]`), nested classes and structs, `Vector2`, `Vector3`, `Vector4`, `Quaternion` and `Color` are supported.
  A null class field is written as an object of its default values.
  A field that refers to a `UnityEngine.Object` throws `NotSupportedException`, as does a NaN or infinite float.
  `FromJson` ignores unknown names, keeps the constructor value of a missing field, returns `default(T)` for empty text, and throws `ArgumentException` for malformed JSON (with line and position), a value of the wrong kind, or an abstract or `Object` type.
- `UnityEngine.Rendering.CommandBuffer`: `name` (starts empty; null becomes empty), `commandCount`, `Clear` (empties the list), `Release` and `Dispose`.
  After `Release` every member except `name` and `Release` throws `ObjectDisposedException`.
  Recording appends a command to the buffer's own list and touches no world state; `Graphics.ExecuteCommandBuffer` or a `ScriptableRenderContext` runs the commands, in order: most go to the world's offscreen list, which a host applies in order with the frame's other work, and the global values and keywords set the global shader state.
  A buffer attached to a camera or light is not run at its event.
  Recorded: `SetRenderTarget` (a `RenderTargetIdentifier` or a list of them for the colors, an optional depth target, where `BuiltinRenderTextureType.Depth` names the depth buffer of the camera target, mip level, cube face and depth slice; the load and store action overloads are accepted and ignored, the engine's choice, because it has no tile memory), `ClearRenderTarget` (all three overloads; an `RTClearFlags.ColorN` bit clears the color), `GetTemporaryRT` (the descriptor forms and the `RenderTextureFormat` and `GraphicsFormat` argument forms; a width or height of zero or below is the screen's size when the buffer runs; anti-aliasing, random write access, memoryless mode and dynamic scale are accepted and have no effect), `ReleaseTemporaryRT`, `SetGlobalFloat`, `SetGlobalInt`, `SetGlobalInteger`, `SetGlobalVector`, `SetGlobalColor`, `SetGlobalMatrix` and `SetGlobalTexture` (each by name and by property id; a texture is a render texture, a temporary render texture by its property name id, a texture asset (a `Texture2D`, `Texture2DArray`, `Cubemap` or `Texture3D`, also named by its `RenderTargetIdentifier`, under the rule of `Shader.SetGlobalTexture`: the world holds it as the asset the host draws by, and one the world cannot send reads as no texture) or none; an id no name was registered for throws `ArgumentException`), `EnableShaderKeyword`, `DisableShaderKeyword`, `EnableKeyword`, `DisableKeyword` and `SetKeyword` (global keywords), `Blit` and `CopyTexture` (into a render texture or a temporary render texture, from a render texture, a temporary render texture or a texture asset (a `Texture2D`, `Texture2DArray`, `Cubemap` or `Texture3D`, the sources `Blit(Texture, ...)` takes: a `CopyTexture` of an array, cube or volume copies the element its source element names, a `Blit` without a material reads the first element, and a source the world cannot send throws `NotSupportedException` when the buffer runs), by object or by `RenderTargetIdentifier`; a temporary is the one allocated under its name id when the buffer's work runs, and work that names one not allocated then is left out; a blit of a texture into itself, a render texture or a temporary, draws with that texture as both ends, so its pass must not sample the source (the engine makes no copy, and a pass that samples the texture it draws into fails); the camera target as a source or destination and a texture asset (`Texture2D`, `Texture2DArray`, `Cubemap` or `Texture3D`) as a render target throw `NotSupportedException`), `DrawMesh` (all four overloads: a mesh, a matrix and a material, with a sub-mesh index from 0 and a shader pass from -1, which draws every pass; the record carries an instance count, 1 for these overloads, which the host draws the sub-mesh that many times for; the host reads the mesh by the identity it was stored under and draws it with the view and projection set before it, and when the buffer runs it first stores a mesh the loaded world does not hold or one edited since the host last stored it (a vertex channel alone included), once, so the frame flush does not send it again and running the buffer again with no edit stores nothing; a null mesh or material throws `ArgumentNullException`, a destroyed one, a sub-mesh outside the mesh or a pass below -1 throws `ArgumentException` (a mesh or material destroyed, or a sub-mesh the mesh lost, after recording throws it when the buffer runs, before anything is stored for it), and a property block that holds values is copied when `DrawMesh` is called and drawn as the draw's own block, between its per-draw values and the material, so later edits to the block change no recorded draw (properties the block does not hold still read the material and the globals as they are when the frame is drawn); an empty or null block records none, and a block that holds an array or a buffer throws `NotSupportedException` naming `CommandBuffer.DrawMesh(properties)`) and `DrawRendererList` (draws a renderer list made by `ScriptableRenderContext.CreateRendererList` or `CreateShadowRendererList`; the null list throws `ArgumentException` and records nothing; the world refuses the draw when the buffer runs after the frame that made the list ended).
  In `CommandBuffer.SetRenderTarget` overloads with an explicit depth argument, a `RenderBuffer` must match a live `RenderTexture.colorBuffer` or `RenderTexture.depthBuffer` in the corresponding slot. Here `default(RenderBuffer)` in the depth slot records an explicit `None`, disabling depth. A default color, forged, stale, ownerless nonzero or wrong-slot token throws `ArgumentException` before recording. Whole render textures and temporary targets identified by their texture or property name continue to work in the other `SetRenderTarget` overloads and commands. A buffer token in a color-only overload or another command remains unsupported.
  `GenerateMips(rt)` records the same request for the render texture the `RenderTargetIdentifier` names, which the host answers when it reaches the command; the world refuses it when the buffer runs if the texture has a single mip level, and a temporary render texture, the camera target or no target throws `NotSupportedException` naming `CommandBuffer.GenerateMips`.
  `DrawRenderer(renderer, material[, submeshIndex[, shaderPass]])` reads the renderer when the buffer runs and draws its mesh filter's mesh at its transform, with the property block it holds then, as `DrawMesh` would; only a `MeshRenderer` is drawn (any other renderer throws `NotSupportedException` naming its object, the material and the shader), and a renderer with no mesh or without the sub-mesh then is refused when the buffer runs.
  `SetWireframe(false)` records nothing, since the engine draws solid triangles only; `SetWireframe(true)` throws `NotSupportedException`.
  `SetupCameraProperties(camera)` records the camera's view, projection and target as they are when called; a null camera throws `ArgumentNullException` and a destroyed one `InvalidOperationException`.
  It leaves attachment bindings unchanged, including when a later pass binds an intermediate target, and the shader projection has the same convention whether the camera renders to a texture or to the screen.
  `SetGlobalVectorArray` and `SetGlobalMatrixArray` (by name and by property id, from an array or a list) check and copy the array when they are called and set it when the buffer runs, in the managed global store and the world's global state: 1 to 1023 elements, every component finite, a name of 1 to 256 UTF-8 bytes and an id some name was registered for, otherwise `ArgumentNullException` or `ArgumentException` and nothing is recorded; a matrix is sent column by column; changing the array or list afterwards, or clearing, re-recording or releasing the buffer after it was queued, does not change what is sent; a released buffer throws `ObjectDisposedException` before any other check.
  A NaN or infinity in a global float, vector, color or matrix a buffer sets is sent to the world as 0, the rule a material property follows, because the world holds finite values only; the array forms refuse it instead.
  A global value, array or keyword a buffer sets is set when the buffer runs, the way `Shader.SetGlobal*`, `Shader.EnableKeyword` and `Shader.DisableKeyword` set it: the managed global and the world's global shader state hold it afterwards, `Shader.GetGlobal*` and `Shader.IsKeywordEnabled` read it back, and it stays set in later frames' work until something sets it again.
  The world orders the write in front of the next offscreen record, so the host still applies it at its place among the buffer's commands, with each name once and the last value it has between two records.
  `SetGlobalInt` is a float global, as `Shader.SetGlobalInt` makes it, and `SetGlobalInteger` an integer one.
  A global set to a temporary render texture is the exception: a temporary has no identity beyond its frame's work, so that global stays an ordered record of the frame, changes neither `Shader.GetGlobalTexture` nor the world's state, and is gone with the frame's work.
  A name the world refuses (empty, or over 256 UTF-8 bytes) throws `ArgumentException` when the buffer runs, before any global changes.
  `ClearRandomWriteTargets` records nothing, because the engine binds no random-write targets.
  `SetInstanceMultiplier(1)` records nothing, since each draw already runs the instances it names; any other multiplier throws `NotSupportedException` naming the value, because the engine does not render several views per draw.
  `BeginSample` and `EndSample` record nothing, because the engine has no profiler capture.
  `SetExecutionFlags` keeps `None` or `AsyncCompute` on an empty buffer and changes nothing about how it runs, since the engine runs every buffer in order on one queue; on a buffer that holds commands it throws `InvalidOperationException`, and another flag throws `ArgumentException`.
  `SetShadingRateFragmentSize`, `SetShadingRateCombiner`, `SetShadingRateImage`, `ResetShadingRate` and `SetFoveatedRenderingMode` record nothing, because the engine shades every pixel at the full rate and reports no foveated rendering capability.
  `CreateAsyncGraphicsFence` and `CreateGraphicsFence` give a fence that has passed and `WaitOnAsyncGraphicsFence` records nothing, because the engine runs a frame's work in order on one queue.
  Render passes (`BeginRenderPass`, `NextSubPass`, `EndRenderPass`) become the bindings and clears they imply: each attachment whose load action is Clear is bound alone and cleared to its clear values, then each sub-pass binds its color outputs with the depth attachment; store actions, resolve targets, samples, sub-pass inputs and flags have no effect, the engine's choice.
  Nesting a pass, a sub-pass with no pass open or past the last, and an attachment index the pass lacks throw.
  The form with a shading-rate image attachment index takes only -1 (none) and then records what the form without it records; another index throws `NotSupportedException` naming the parameter, because the engine has no shading-rate images.
  `SetViewProjectionMatrices` records both matrices; the draws after it use them until the next camera setup or change, with the bound targets unchanged, and the world refuses a value that is not finite.
  `SetViewport(Rect)` records the rectangle in pixels of the bound targets, from the bottom left, that the draws after it cover; every `SetRenderTarget` overload and a camera setup reset it to the whole target.
  A component that is not finite or a negative width or height throws `ArgumentException` naming `CommandBuffer.SetViewport` and records nothing.
  A draw (`DrawRendererList`, `DrawMesh`, `DrawProcedural`) while the viewport lies inside the targets maps its clip space to the rectangle, with depth over the whole range; a viewport that covers the target draws as if none were set, and a draw while the viewport has no area or reaches outside the target is left out with the reason `PartialViewport` in the flush report.
  A `ClearRenderTarget` while the viewport leaves part of the targets uncovered is left out with the same reason, because the host clears whole targets, and `Blit` and `CopyTexture`, which name their own target, ignore the viewport.
  `EnableScissorRect(Rect)` records a rectangle in pixels of the bound targets, from the bottom left, that clips the draws after it (`DrawRendererList`, `DrawMesh`, `DrawProcedural`) until `DisableScissorRect()`, a `SetRenderTarget` or a camera setup; a component that is not finite or a negative width or height throws `ArgumentException` naming `CommandBuffer.EnableScissorRect` and records nothing.
  The host rounds the rectangle to whole texels and drops the part outside the target, a rectangle with no texel left draws nothing, and a clear and `Blit` and `CopyTexture` ignore it.
  `SetGlobalDepthBias(bias, slopeBias)` records the constant and slope-scaled depth bias of the draws after it, until the next call (0 and 0 end it); a value that is not finite throws `ArgumentException` naming `CommandBuffer.SetGlobalDepthBias` and records nothing.
  The host applies the two values as given: the constant, rounded to an integer, and the slope scale are the terms of the pipeline's depth bias, which replaces the bias of the shader pass (the engine's shader passes carry none) and applies to triangles only.
  The units of the constant are the pipeline's (the smallest depth step of the buffer), which may differ from the units Unity gives the same number; a reversed depth buffer takes both negated, so the bias moves the stored depth away from the viewer in either convention.
  `DrawProcedural` without an index buffer records a draw of generated vertices in order with the other commands: the matrix, the material, the shader pass (-1 draws every pass), the topology and the vertex and instance counts (one instance when the count is omitted).
  The offscreen host draws it into the targets bound at that point with the view and projection and the globals in force there; the shader makes each vertex from its vertex and instance index, and when a drawn pass's vertex stage reads vertex inputs, the whole procedural draw is left out with the reason `ProceduralVertexInputs` in the flush report while the rest of the frame draws.
  Zero vertices or instances keep their place and draw nothing.
  A null or destroyed material, a pass below -1, a matrix component that is not finite and a negative count throw when called, and a material destroyed afterwards throws when the buffer runs.
  Triangles and lines are drawn; `Quads`, `LineStrip` and `Points` and a property block that holds a value throw `NotSupportedException`.
  `DrawMeshInstancedIndirect(mesh, submeshIndex, material, shaderPass, ComputeBuffer bufferWithArgs, argsOffset, properties)` records a `DrawMesh` of the whole sub-mesh with the identity matrix and as many instances as the args buffer holds when the command buffer runs (the second of its five integers, read at `argsOffset` from the contents the CPU wrote, again each time the buffer runs; zero keeps the draw's place and draws nothing).
  The call refuses what `DrawMesh` refuses and throws `ArgumentException` for a null args buffer or an `argsOffset` that is negative, not a multiple of 4, or leaves fewer than five integers.
  When the buffer runs, an index count or start index that is not the sub-mesh's, a base vertex that is not its base vertex, a start instance other than 0 and a negative instance count throw `NotSupportedException` naming the field and record nothing, because the host draws whole sub-meshes.
  An args buffer that has been bound to a compute kernel with `ComputeShader.SetBuffer` may be written on the GPU, so its CPU copy is not read and none of the checks above run on it: the draw is recorded with the buffer and the byte offset (`disunity_offscreen_draw_mesh_indirect`), and the host reads the five integers on the GPU where the kernel wrote them. The call still throws `ArgumentException` for an offset that is negative, not a multiple of 4 or leaves fewer than five integers, and a released buffer throws `ObjectDisposedException` when the buffer runs. A buffer written by the GPU in another way is not detected, and the host draws it from the CPU copy.
  The structured buffers a draw's material binds with `Material.SetBuffer` travel in the graphics snapshot; the host's binding of them to the draw's shader is the render program's.
  The immediate `Graphics.DrawMeshInstancedIndirect` and a `GraphicsBuffer` args buffer are not recorded.
  Members that would draw procedural geometry from an index buffer or set a global float array throw `NotSupportedException` naming the member: the three `DrawProcedural` forms with an index buffer (tracked in the Hubnot issue "Record CommandBuffer.DrawProcedural in the offscreen host"), every `SetGlobalFloatArray` overload (by name and by property id, from an array or a list: the world and the host have no float array, so a value could not be received; nothing is recorded or changed).
  The static field `ThrowOnSetRenderTarget` starts false; while it is true every `SetRenderTarget` overload throws `InvalidOperationException` and records nothing.
- `UnityEngine.Rendering.Watermark`: `IsVisible` returns false: the engine draws no watermark over the frame.
- `Unity.Baselib.LowLevel.Binding`: The platform layer Unity Transport calls.
  Page memory: `Baselib_Memory_GetPageSizeInfo` (the system page size), `AllocatePages` (aligned to the requested multiple of the page size and zeroed; a page size that is not a power of two or no pages fails), `ReleasePages` and `SetPageState` (accepted; pages stay readable and writable).
  Timers: high-resolution ticks, their nanosecond ratio, time since startup and `WaitForAtLeast`.
  Registered-buffer UDP sockets over non-blocking OS sockets: buffers, slices, endpoints, `Socket_UDP_Create`, `Schedule`/`Process`/`WaitForCompleted`/`Dequeue` for receive and send (each queue holds at most the size given at creation), `GetNetworkAddress`, `SetIPv4DontFragHeader` and `Close`.
  Errors: `Baselib_ErrorState_Explain` writes the error code's name, and at the fuller verbosity the platform error number, as zero-terminated UTF-8 cut to the buffer, and returns the length the whole text needs.
  Binding a port another socket holds fails with `AddressInUse`.
  Any other Baselib function is missing.
- `Unity.TLS.LowLevel.Binding`: The data types and the client callback delegates Unity Transport loads.
  No TLS function is implemented, so a secured connection fails naming the first one it calls.
- `ComputeBuffer`: The constructors `(count, stride)`, `(count, stride, type)` and `(count, stride, type, mode)` (a count or stride of zero or less throws `ArgumentException`), `count`, `stride`, `IsValid`, `Release` and `Dispose` (the same operation, repeatable; `count` and `stride` still read afterwards).
  The world holds the contents from the first use and checks the shape then: a stride that is a multiple of 4 from 4 to 2048, at most 256 MiB, otherwise `ArgumentException`.
  `SetData` takes an array, a `List<T>` or a `NativeArray<T>`, each with or without a managed start, buffer start and count, and writes the elements' bytes; `GetData` takes an array with or without those offsets and copies the bytes out, running the host's GPU flush first only for a buffer a kernel binds (`ComputeShader.SetBuffer`); only kernels write buffers on the GPU, so any other buffer holds what the CPU wrote.
  A flush handler that fails does not fail `GetData`: the engine logs the handler's reason once per distinct reason and `GetData` returns what the CPU holds.
  Without a handler `GetData` returns what the CPU wrote, zeros for the rest.
  The element type of an array need not match the stride (the engine's choice is that the stride only sizes the buffer): offsets and counts are in elements of the array's type, and the byte range they name has to fit the buffer, so a buffer of one 20 byte element takes five unsigned integers.
  A range outside the array, a byte range past the end of the buffer, or an element type without a fixed size throws `ArgumentException` or `ArgumentOutOfRangeException`, and any contents call after `Release` throws `ObjectDisposedException`.

## Values and utilities

- `Vector2`, `Vector3`, `Vector4`: Constructors, fields, indexers, the direction and infinity constants, `magnitude`, `sqrMagnitude`, `normalized`, `Normalize`, `Set`, `Scale`, the arithmetic and equality operators, conversions between the vector types, `Lerp`, `LerpUnclamped`, `MoveTowards`, `Distance`, `Dot`, `Min`, `Max` and `ClampMagnitude`.
  `Vector2` also has `Angle`, `SignedAngle`, `Reflect`, `Perpendicular` and `SmoothDamp`.
  `Vector3` also has `Cross`, `Angle`, `SignedAngle`, `Project`, `ProjectOnPlane`, `Reflect`, `RotateTowards`, `Slerp`, `SlerpUnclamped`, `OrthoNormalize` and `SmoothDamp`.
  `Vector4` also has `Project`.
- `Vector2Int`, `Vector3Int`: Constructors, fields, indexers, direction constants, integer arithmetic and equality operators, `magnitude`, `sqrMagnitude`, `Distance`, `Min`, `Max`, `Clamp`, `Scale`, and `FloorToInt`, `CeilToInt` and `RoundToInt` from the floating-point vectors.
- `Quaternion`: Constructor, fields, indexer, `identity`, multiplication (of quaternions and of a vector), `Euler`, `eulerAngles`, `AngleAxis`, `ToAngleAxis`, `FromToRotation`, `LookRotation`, `Inverse`, `Normalize`, `normalized`, `Dot`, `Angle`, `Lerp`, `LerpUnclamped`, `Slerp`, `SlerpUnclamped`, `RotateTowards` and the `Set...` forms.
- `Matrix4x4`: Fields (`m00` to `m33`), indexers, `identity`, `zero`, multiplication, `TRS`, `Translate`, `Rotate`, `Scale`, `LookAt`, `Ortho`, `Perspective`, `Frustum`, `inverse`, `transpose`, `determinant`, `Inverse3DAffine`, `isIdentity`, `ValidTRS`, `decomposeProjection`, `lossyScale`, `rotation`, `GetPosition`, `GetRow`, `GetColumn`, `SetRow`, `SetColumn`, `SetTRS`, `MultiplyPoint`, `MultiplyPoint3x4`, `MultiplyVector` and `TransformPlane`.
- `Color`, `Color32`: Fields, constructors, indexers, arithmetic and equality operators, `Lerp`, `LerpUnclamped`, `gamma`, `linear`, `grayscale`, `maxColorComponent`, `HSVToRGB`, `RGBToHSV`, the conversions between `Color` and `Color32` and between `Color` and `Vector4`, and the named colors (`white`, `black`, `clear`, `red`, `aliceBlue` and the rest of the list in `csharp/Disunity/Math/Color.cs`).
- `Rect`, `RectInt`: Constructors, fields, `position`, `size`, `center`, `min`, `max`, the edges, `Contains`, `Overlaps` and equality.
  `Rect` also has `MinMaxRect`, `NormalizedToPoint` and `PointToNormalized`.
  `RectInt` also has `SetMinMax`, `ClampToBounds` and `allPositionsWithin`.
- `Bounds`, `BoundsInt`: Constructors, `center`, `size`, `extents`, `min`, `max`, `SetMinMax`, `Contains`, `Encapsulate`, `Expand`, `Intersects` and equality.
  `Bounds` also has `ClosestPoint`, `SqrDistance` and `IntersectRay`.
  `IntersectRay` includes the box surface and treats only an exactly zero direction component as parallel.
  `BoundsInt` also has `ClampToBounds` and `allPositionsWithin`.
- `Plane`, `Ray`, `GeometryUtility`: `Plane` has `normal`, `distance`, `GetSide`, `SameSide`, `GetDistanceToPoint`, `ClosestPointOnPlane`, `Raycast`, `Flip`, `Translate`, `Set3Points` and `SetNormalAndPosition`.
  `Ray` has `origin`, `direction` and `GetPoint`.
  `GeometryUtility` has `CalculateFrustumPlanes` (for a camera or a matrix, into an array, a span or a new array; an array shorter than six planes throws `ArgumentException`), `CalculateBounds`, `TryCreatePlaneFromPolygon` and `TestPlanesAABB`.
- `LayerMask`, `RenderingLayerMask`: `LayerMask` has `value`, implicit conversion to and from `int`, `NameToLayer` (-1 for an unknown name), `LayerToName` (empty for an unnamed layer) and `GetMask` (an unknown name adds no bits); the host supplies the project's layer names.
  `RenderingLayerMask` has 32 mask-bit slots. A player scene plan supplies rendering-layer names in slot order from its `TagManager`; unnamed slots remain empty. `NameToRenderingLayer`, `RenderingLayerToName`, `GetMask` and the count and mask queries use that table. A newly loaded world starts with `Default` at slot 0; when the plan omits `rendering_layers`, the loader leaves the current table alone.
- `SortingLayer`: `UnityEngine.SortingLayer`: `id`, `name`, `value`, static `layers` (in drawing order), `NameToID`, `IDToName`, `GetLayerValueFromID`, `GetLayerValueFromName` and `IsValid`.
  The engine starts with `Default` (id 0, value 0) alone.
  A player scene plan replaces the table with the player's sorting layers from its `TagManager`, in drawing order; if the list has no layer with id 0, `Default` is added first.
  The value of a layer is its position relative to `Default`, so layers drawn before it are negative.
  An unknown name gives id 0 and value 0, and an unknown id gives the empty name and value 0 (as the public API does); `NameToID(null)` throws `ArgumentNullException`.
  The host sets the table with `DisunityHost.SetSortingLayers` (names and ids must each be unique, otherwise `ArgumentException`) and restores it with `ClearSortingLayers`.
  The table names layers only: the native renderer and sorting records hold the layer id, and drawing does not read the layer's value yet.
  `Light2D.affectedSortingLayers` keeps ids.
- `Hash128`, `BoundingSphere`: `Hash128` is two 64-bit words: constructors from four `uint` or two `ulong`, `u64_0`, `u64_1`, `isValid` (false for a default hash), `Parse` (32 hex digits of either case; any other text gives an invalid hash), `ToString` (32 lowercase hex digits, first word first), `Compute` and `Append` for `string`, `int`, `float`, arrays, lists and `NativeArray`, equality and ordering by word.
  Hashing is the engine's choice: `Append` takes the first 16 bytes of SHA-256 over the current hash and the appended bytes (strings as UTF-8, numbers little-endian, arrays in memory order), so it is deterministic and depends on append order.
  `BoundingSphere` is the data `position` and `radius`, a constructor from a `Vector4` (x, y, z, then radius) and exact equality.
- `UnityEngine.Rendering.FilteringSettings`, `RenderQueueRange`, `RenderQueue`, `SortingLayerRange`, `SortingSettings`, `DrawingSettings`: Data a scriptable render pipeline builds a draw from.
  `FilteringSettings` takes a render queue range (null means all), layer mask, rendering layer mask and an exclude-motion-vectors flag, and has `defaultValue`, the sorting layer range and equality.
  `RenderQueueRange` has `all` (0 to 5000), `opaque` (0 to 2500) and `transparent` (2501 to 5000).
  `SortingSettings(camera)` copies the camera's view matrix and position; a null camera throws `ArgumentNullException`.
  `DrawingSettings` holds 16 shader pass names (`SetShaderPassName` and `GetShaderPassName` throw `ArgumentOutOfRangeException` past 15), per-object data, the main light index (-1), instancing (on), dynamic batching (off) and the override and fallback material and shader.
  Nothing culls, sorts or draws with them yet.
- `UnityEngine.Rendering.ShadowDrawingSettings`, `ShadowObjectsFilter`: Plain data with value equality: `cullingResults`, `lightIndex`, `splitData`, `objectsFilter` (starts `AllObjects`), `useRenderingLayerMaskTest` (starts false) and `projectionType` (starts `Perspective` unless the constructor is given one).
  `ScriptableRenderContext.CreateShadowRendererList` draws the casters the culling result's layer mask keeps whose bounds meet the split, whether or not the camera sees them (see `ScriptableRenderContext`). The split is `splitData`; when that is the default value, the n-th list made for a light since `CullShadowCasters` on the culling result takes the n-th split of that light's range in the infos the call passed, and a list past the range keeps the default split.
- `UnityEngine.Rendering.RenderStateBlock`, `RenderStateMask`, `BlendState`, `RenderTargetBlendState`, `DepthState`, `RasterState`, `StencilState`: Data with the defaults of the public API (`defaultValue`: blend one/zero/add writing all channels, depth write with `Less`, back-face culling with depth clip, stencil off with masks 255, `Always` and `Keep`) and equality.
  `StencilState` has no constructor with arguments; its `Set...` methods set both faces.
  `RenderStateBlock(mask)` holds the default of each state and stencil reference 0.
  The engine applies none of these yet.
  Except for `StencilState`, whose all-zero value is its default, a struct made with `new()` and no arguments is zeroed, not the default; use `defaultValue`.
- `UnityEngine.Rendering.VisibleLight`, `VisibleLightFlags`, `VisibleReflectionProbe`, `ShadowSplitData`, `CullingResults`, `AttachmentDescriptor`: Data a culling result and a render pass hold.
  `VisibleLight` and `VisibleReflectionProbe` have read-only properties only the engine sets, and equality; a `VisibleLight` holds its light by instance ID, so it is plain data that a `NativeArray` can hold, and `light` finds the object again (null once it is destroyed).
  `ShadowSplitData` holds up to 10 culling planes (`cullingPlaneCount` past 10 throws `ArgumentException`; a plane index at or past the count throws `IndexOutOfRangeException`), the culling sphere, matrix and near plane.
  `CullingResults` is a handle to the culling result `ScriptableRenderContext.Cull` recorded, together with the lights `Cull` found visible when it ran (equal when the handle is equal; the default value is no result and has no lights).
  `visibleLights` is a `NativeArray` over those lights, valid while the result (or a copy of it) is reachable and never disposed by the caller; a later change to a light does not alter a result already made.
  A light is visible when its `Light` is enabled, its `GameObject` is active in the hierarchy (its own layer does not matter: the culling mask chooses renderers, and a light on a layer the camera does not draw still lights them), its `cullingMask` shares at least one layer with the parameters' culling mask (a light lights only the renderers on its mask's layers, so one that shares none lights nothing the camera draws), and either it is directional or the sphere at its position with radius `range` is not wholly outside any of the six planes of the culling matrix (the planes `GeometryUtility.CalculateFrustumPlanes` gives).
  Directional lights come first, then the others, each group in the order the lights were created.
  `finalColor` is the light's colour times its intensity (alpha unchanged), with the colour converted to linear first when `QualitySettings.activeColorSpace` is `Linear` and `GraphicsSettings.lightsUseLinearIntensity` is on; `lightsUseColorTemperature` is not applied.
  `localToWorldMatrix` is the light's transform matrix, `range` and `spotAngle` are the light's, `occlusionMaskChannel` is -1, and `screenRect` is the full rectangle (0, 0, 1, 1), not computed for any type.
  `flags` has `IntersectsNearPlane` or `IntersectsFarPlane` when a point or spot light's sphere crosses that plane, and none for a directional light.
  `visibleOffscreenVertexLights` and `visibleReflectionProbes` are empty.
  `lightIndexCount`, `reflectionProbeIndexCount` and `lightAndReflectionProbeIndexCount` are 0 (no object has a light list) and `FillLightAndReflectionProbeIndices` leaves its buffer as it is (a null buffer throws `ArgumentNullException`).
  `GetLightIndexMap(allocator)` returns an identity map with one entry per visible light and `SetLightIndexMap` checks that the map has that length (`ArgumentException` otherwise) and stores a copy that later `GetLightIndexMap` calls return, while with no per-object light lists it changes nothing drawn; the reflection probe pair works the same way with zero entries.
  The shadow queries read the renderers once, at the first query on a result: the active, enabled renderers that have a mesh, on the layers the culling mask draws, each as its world box, shadow casting mode and layer.
  The native shadow module (world-simulation's `shadows`, reached through `disunity_shadow_query`) decides which of them cast and shadow a light: a renderer whose `shadowCastingMode` is not `Off`, (`ShadowsOnly` included, which casts a shadow and draws nothing visible: the host leaves it out of every drawing list and of the mesh objects a window draws, and keeps it in the shadow lists), for a directional light, and for a point or spot light those whose box touches the sphere of its `range`.
  Casters outside the camera's view count, since they can shadow what the camera sees.
  `GetShadowCasterBounds` returns true with the world box around those casters, or false with default bounds when there are none.
  `ComputeDirectionalShadowMatricesAndCullingPrimitives(light, splitIndex, splitCount, splitRatio, resolution, nearPlaneOffset, ...)` fits one cascade: `splitRatio` holds the far edge of each of the first three cascades as a fraction of `ScriptableCullingParameters.shadowDistance`, the last cascade ends at the shadow distance, and the slice starts at the camera's near plane.
  The culling sphere (`cullingSphere`) is the sphere around the slice with its radius rounded up to a sixteenth, the view and projection are an orthographic box around that sphere along the light's axes (OpenGL conventions: the view looks down negative z and depth runs from -1 to 1) whose centre is snapped to whole texels of `resolution`, with one texel of padding, so a moving camera shifts the map by whole texels.
  The near plane reaches toward the light over every caster that can shadow the box, plus `nearPlaneOffset`.
  `cullingMatrix` is the projection times the view, and the culling planes (normals into the volume) are the four sides of the box and the plane behind the slice; the side toward the light stays open so casters between the light and the slice stay in.
  `ComputeSpotShadowMatricesAndCullingPrimitives` gives a perspective projection through the light's `spotAngle` and `range`, and `ComputePointShadowMatricesAndCullingPrimitives` one cube face (+x, -x, +y, -y, +z, -z in `CubemapFace` order, looking along the world axis, with a 90 degree field of view plus `fovBias`), each with the four side planes and the far plane.
  They return false with identity matrices and default split data when no renderer casts a shadow the light can affect.
  A split outside `splitCount` (1 to 4), splitRatio values that are not above 0, ascending and at most 1, a resolution below 4 or a cube face outside the six throw `ArgumentException`.
  An index outside the visible lights throws `ArgumentOutOfRangeException` from all of them.
  `AttachmentDescriptor` takes a `GraphicsFormat` or `RenderTextureFormat`, starts with load and store `DontCare`, invalid targets, clear color transparent black, depth 1 and stencil 0 (the engine's choice), and `ConfigureTarget`, `ConfigureResolveTarget` and `ConfigureClear` adjust the load and store actions together.
  The engine runs no render pass yet.
- `UnityEngine.Rendering.ScriptableCullingParameters`, `LODParameters`: What culling a camera's view needs, filled by `Camera.TryGetCullingParameters`: `cullingMask`, `sceneMask`, up to 10 planes (`cullingPlaneCount` past 10 throws `ArgumentException`, a plane index at or past the count `IndexOutOfRangeException`), `isOrthographic`, `lodParameters`, `cullingMatrix`, `origin`, `shadowDistance`, `cullingOptions`, `reflectionProbeSortingCriteria`, the stereo matrices and separation, `accurateOcclusionThreshold`, `maximumPortalCullingJobs`, `maximumVisibleLights` (stored; `Cull` reports every visible light whatever the limit), `conservativeEnclosingSphere`, `numIterationsEnclosingSphere`, `layerCount` (32) and a cull distance for each layer (`GetLayerCullingDistance`, `SetLayerCullingDistance`; a layer outside 0 to 31 throws `IndexOutOfRangeException`).
  Plain data compared by value; a script may change it before `Cull`.
  `LODParameters` holds the position, field of view, orthographic flag and size, and pixel height the level of detail is chosen from.
- `UnityEngine.Jobs.TransformAccessArray`: A list of transforms kept managed-side: `TransformAccessArray(capacity)`, `(Transform[])`, `Allocate`, `length`, `capacity` (grows on `Add` and `SetTransforms`; setting it below `length` throws `ArgumentOutOfRangeException`), `Add`, `RemoveAtSwapBack`, the indexer, `SetTransforms`, `isCreated` and `Dispose`.
  A null transform throws `ArgumentNullException` and an index outside the length throws `IndexOutOfRangeException`.
  Copies share one list and disposing one disposes all.
  Every member except `isCreated` of a disposed or default array throws `InvalidOperationException`.
  `IJobParallelForTransform` jobs run at once: `Schedule`, `ScheduleByRef` and `Run` (with `EarlyJobInit`) call `Execute(index, TransformAccess)` for each transform in order on a copy of the job and return a completed handle.
  A `TransformAccess` reads and writes `position`, `rotation`, `localPosition`, `localRotation`, `localScale` and the two matrices of its transform, plus `SetPositionAndRotation` and `GetPositionAndRotation`; a destroyed transform gives an access with `isValid` false, and a default access throws `InvalidOperationException` from every member but `isValid`.
- `UnityEngine.Cubemap`: A `Texture` of six square faces that holds a size (1 to 16384), a format, a mip count (clamped to the full chain) and the bytes of its faces, made from a `TextureFormat` with a mip chain flag or count, or a `GraphicsFormat` with creation flags.
  `width` and `height` are the size, `dimension` is `Cube`, `format` is the texture format (`RGBA32` when the graphics format has none).
  The faces are stored in the order +X, -X, +Y, -Y, +Z, -Z, each with its whole mip chain and its rows from the bottom up; a format the engine has no layout for (a crunched one) keeps no bytes.
  A material or a property block that holds a cubemap sends it to the host as an asset texture under a renderer identity, and the host stores its six faces, `Cube` dimension and `GraphicsFormat` under that identity as it does for a `Texture2DArray`, and draws the shader slots that declare a cube from them; a sampler change reaches the host.
  A destroyed cubemap is sent as no texture, and so is one with no bytes or more than the 512 MiB the host stores, which logs a warning naming it.
  The engine holds no pixel codec for the faces, so `GetPixel`, `SetPixel`, `GetPixels`, `SetPixels` and `Apply` throw `NotSupportedException` naming the member.
  A player's plans build cubemaps from their object (size, `TextureFormat`, colour space, mip count, sampler and the bytes of the faces).
- `UnityEngine.Rendering.ShaderKeyword`: A global keyword by name, the older form of `GlobalKeyword`: `name`, `index` (its registration order among names made this way), `IsValid()` (the name is not empty), `GetKeywordType()` (`UserDefined`, or `None` for an invalid keyword) and equality by name.
  A null name throws `ArgumentNullException`.
- `Unity.IO.LowLevel.Unsafe.FileHandle`, `ReadHandle`: The handles of asynchronous reads.
  The engine has no read manager, so the default value is the only one: `IsValid()` is false, a file's `Status` is `Absent`, a read's `Status` is `Failed`, `GetBytesRead()` is 0 and `Close`, `Cancel` and `Dispose` do nothing.
- `UnityEngine.VFX.VFXCameraXRSettings`: Plain data: `viewTotal`, `viewCount` and `viewOffset`.
  The engine has no stereo, so a pipeline fills in one view.
- `GUIContent`: The text, image and tooltip of an interface element, as plain data: the constructors for each combination and a copy, `text`, `image`, `tooltip` (a null text or tooltip becomes empty), `none` (one shared empty value), `Temp` (one scratch value that every call refills, resetting the parts it does not set), `ClearStaticCache` (empties that scratch value) and `ToString` (the text).
  The engine has no immediate-mode interface, so nothing draws it.
- `Unity.IO.LowLevel.Unsafe.ReadCommand`, `ReadCommandArray`: Plain data: a read of `Size` bytes from `Offset` of a file into `Buffer`, and a pointer to a list of them with a count.
  The engine has no asynchronous read manager, so nothing runs a command.
- `UnityEngine.Rendering.ScriptableRenderContext`, `RendererList`, `RendererListParams`: Declared so a scriptable render pipeline loads and links.
  `ExecuteCommandBuffer(buffer)` copies the buffer's commands onto the engine's pending list, in order, and `Submit()` sends the pending commands to the world in order and empties the list; the list is the engine's single one, so every copy of a context shares it.
  `Cull(ref parameters)` queues a culling record for the world's renderers, collects the visible lights for the parameters at the call and returns a distinct `CullingResults` handle that carries them; parameters that did not come from `Camera.TryGetCullingParameters` throw `InvalidOperationException`.
  `SetupCameraProperties(camera)` reads the camera's view matrix, projection matrix and target when it is called (a target texture, or the camera target for the screen) and queues a camera setup record; a null camera throws `ArgumentNullException`, a destroyed one `InvalidOperationException` and `stereoSetup: true` `NotSupportedException`.
  `EmitGeometryForCamera(camera)` is static and checks only that the camera is not null (`ArgumentNullException`): it asks for canvas geometry for the camera's culling, and the engine draws canvases from the world's canvas renderers whether or not a pipeline asks, so there is no geometry to emit.
  Queued records reach the world's offscreen list at `Submit()`, in order with the executed command buffers; the host drops what a pipeline queued and did not submit when its `Render` returns.
  `HasInvokeOnRenderObjectCallbacks` reports whether an active, enabled script defines `OnRenderObject`, and `InvokeOnRenderObjectCallback` calls each such script at once.
  The other members (`ExecuteCommandBufferAsync`, `SubmitForRenderPassValidation`, `DrawRenderers` in its three forms, `DrawSkybox`, `DrawGizmos`, `DrawUIOverlay`, `DrawWireOverlay`, the render pass and sub pass members) throw `NotSupportedException` naming the member, because the engine does not draw through a context yet.
  The struct holds no data and all values are equal.
  `CreateRendererList(ref RendererListParams)` makes a list of the renderers a culling result kept that have a pass named in the drawing settings (the pass names up to the first empty slot, at least one). For offscreen drawing lists, the queue range filters candidates; the ordinary layer test selects the renderer's object-layer bit and the rendering-layer test selects a nonzero intersection between the renderer mask and list mask. These filters apply independently. Lists are sorted by the sorting criteria and drawn with the per-object data and override material and pass; `CreateShadowRendererList(ref ShadowDrawingSettings)` makes a list of the shadow casters for one light: the renderers the culling result's layer mask keeps whose bounds meet the split (the planes of a directional split, otherwise its sphere), whether or not the camera sees them, with the light index, the split's culling planes and sphere, the objects filter, the projection and whether casters must share a rendering layer with the light.
  Both send the pending commands first, in order, because the world must hold the culling result, and return a list the world recorded.
  A default culling result, a drawing settings value without a pass name, a queue range whose lower bound is above its upper bound, a destroyed override material or a negative light index throws `ArgumentException`.
  A list lasts for the frame that made it, and `CommandBuffer.DrawRendererList` draws it.
  `QueryRendererListStatus` reports `kRendererListInvalid` for the null list, `kRendererListEmpty` for an overlay UI list without the `UIToolkit_UGUI` subset, and `kRendererListPopulated` for other lists, including overlay lists with that subset.
  `CreateUIOverlayRendererList` (with or without a `UISubset`) returns a valid list. Drawing a list whose subset includes `UIToolkit_UGUI` records the overlay UI position in offscreen work; lists without that bit record nothing. Screen Space - Overlay canvases draw at the last such position, using globals at that point, or at frame tail when none was recorded. Screen Space - Camera material spans draw with matching ordinary renderer lists. A null camera throws `ArgumentNullException`.
  The world builds a renderer list when it is created, so `PrepareRendererListsAsync` has no list left to prepare.
  `RendererList.isValid` is true for a list the world recorded and false for the null list (the static read-only field `nullRendererList`, the default value); lists are equal when their ids are equal, and overlay lists also require equal subsets and cameras.
  `RendererListParams` is data (culling results, drawing and filtering settings, tag name and values, state blocks); it is valid once its culling results hold a culling result, and the engine reads the tag name, tag values and state blocks from none of them.
  The host draws each list item with `unity_LightData` set to `(0, 0, z, 0)`, where `z` is 1 when the main light of the list's culling result affects the renderer and 0 when it does not.
  That main light is the first directional light whose culling mask shares a layer with the culling result's mask (the lights `CullingResults.visibleLights` holds), and it affects the renderers on the layers of its own culling mask.
- `UnityEngine.Rendering.RenderTargetIdentifier`: Names a render target: a `RenderTexture` (by its instance id), a property name id or string (a temporary render texture), `BuiltinRenderTextureType.CameraTarget` or `None`, with a mip level, cube face and depth slice.
  A command buffer resolves it when the command is recorded: a render texture is a world render texture (created on first use, as a blit does), an id or string is a temporary by name id, `CameraTarget` is the target of the camera being rendered and `None` is nothing.
  Whole render textures and temporary render textures remain valid in the overloads and commands that accept a `RenderTargetIdentifier`.
  A `RenderBuffer` identifier is accepted only as an explicit color or depth target in `CommandBuffer.SetRenderTarget`; the token must exactly match the corresponding surface of its live render texture.
  `BuiltinRenderTextureType.Depth` names the camera depth in the depth slot. Unsupported built-ins (G-buffer, motion vectors, current active), a plain texture used as a render target and a `RenderBuffer` used as a render-pass attachment throw `NotSupportedException`.
  Two identifiers are equal when every field is equal.
- `UnityEngine.Rendering.SubPassDescriptor`, `AttachmentIndexArray`: Plain data a render graph holds: a list of up to eight attachment indices (each starting at -1, `Length` the count in use, an index outside the length throws `IndexOutOfRangeException`) and a sub-pass of input and color output lists with flags, as fields.
  Compared by value.
  The engine does not run render passes yet.
- `UnityEngine.Rendering.RenderPipelineManager`: The events `beginContextRendering`, `endContextRendering`, `beginFrameRendering`, `endFrameRendering`, `beginCameraRendering`, `endCameraRendering`, `activeRenderPipelineCreated` and `activeRenderPipelineDisposed` accept and drop handlers.
  The host raises `activeRenderPipelineCreated` after it stores a newly created pipeline as `currentPipeline` and `activeRenderPipelineDisposed` after it disposes one (`currentPipeline` is already null then).
  The context, camera and frame events are raised by the pipeline's own calls of the `RenderPipeline` helpers; the host raises none of them.
  A pipeline that never calls `BeginContextRendering` or `EndContextRendering` fires neither context event.
  `currentPipeline` is null with no active pipeline asset, before the first step creates the pipeline, and when `CreatePipeline` threw.
- `UnityEngine.Rendering.SupportedRenderingFeatures`: `active` holds the feature set of the active pipeline (a default set at first; assigning null throws `ArgumentNullException`), and a pipeline's constructor replaces it.
  The instance flags `overridesEnvironmentLighting`, `overridesFog`, `overridesOtherLightingSettings`, `overridesLODBias`, `overridesMaximumLODLevel`, `overridesEnableLODCrossFade`, `overridesRealtimeReflectionProbes`, `overridesLightProbeSystem`, `overridesShadowmask`, `rendersUIOverlay` and `skyOcclusion` default to false, and `editableMaterialRenderQueue`, `autoAmbientProbeBaking`, `autoDefaultReflectionProbeBaking`, `lightProbeProxyVolumes`, `motionVectors`, `supportsHDR` (the engine's choice of default), `receiveShadows`, `reflectionProbes`, `reflectionProbesBlendDistance` and `particleSystemInstancing` to true.
  The engine stores them and reads none.
  Members are added as the player's pipeline asks for them.
- `UnityEngine.Experimental.GlobalIllumination.Lightmapping`: `SetDelegate` holds the `RequestLightsDelegate` a pipeline sets, `GetDelegate` reads it and `ResetDelegate` clears it.
  The engine bakes no lighting and never calls the delegate.
  `LightDataGI`, `LinearColor` and `LightMode` hold the fields a delegate fills; their `Init` methods do not exist yet.
- `UnityEngine.Profiling.Sampler`, `CustomSampler`, `Recorder`: `Sampler.Get(name)` returns the same valid sampler for the same name, `GetNames` lists the samplers made, and `GetRecorder` returns one recorder per sampler.
  `CustomSampler.Create` returns one custom sampler per name (and replaces a plain sampler of that name); `Begin` and `End` do nothing.
  The engine has no profiler capture, so `Recorder` reads 0 for elapsed time and sample block counts, `FilterToCurrentThread` and `CollectFromAllThreads` do nothing, and `enabled` is stored.
- Formatting: `ToString` on `Vector2`, `Vector3`, `Vector2Int`, `Quaternion` and `Color` prints as current Unity does, for example `(1.00, 2.00)` and `RGBA(1.000, 0.000, 0.000, 1.000)`.
  The other value types above also implement `ToString` and `IFormattable`.
- `Mathf`: `PI`, `Infinity`, `NegativeInfinity`, `Epsilon`, `Deg2Rad`, `Rad2Deg`; `Abs`, `Sign`, `Min`, `Max`, `Clamp`, `Clamp01`, `Floor`, `Ceil`, `Round`, `FloorToInt`, `CeilToInt`, `RoundToInt`, `Sqrt`, `Pow`, `Exp`, `Log`, `Log10`, `Sin`, `Cos`, `Tan`, `Asin`, `Acos`, `Atan`, `Atan2`, `Approximately`, `Lerp`, `LerpUnclamped`, `InverseLerp`, `LerpAngle`, `DeltaAngle`, `MoveTowards`, `MoveTowardsAngle`, `SmoothStep`, `SmoothDamp`, `SmoothDampAngle`, `Repeat`, `PingPong`, `IsPowerOfTwo`, `NextPowerOfTwo`, `ClosestPowerOfTwo`, `GammaToLinearSpace`, `LinearToGammaSpace`, `Gamma`, `PerlinNoise`, `PerlinNoise1D`, `FloatToHalf`, `HalfToFloat` and `CorrelatedColorTemperatureToRGB`
- `Random`: `value`, `Range(int, int)`, `Range(float, float)`, `insideUnitCircle`, `insideUnitSphere`, `ColorHSV`, `InitState`, `state`.
  A seed always repeats its sequence, but the values differ from Unity's for the same seed.
  Setting `state` to all zeros throws `ArgumentException`, and `Range(int, int)` with a maximum below the minimum throws `ArgumentOutOfRangeException`.
- `Debug`: `Log`, `LogWarning`, `LogError`, `LogAssertion`, `LogException` and the `Format` forms write to standard output and raise `Application.logMessageReceived`.
  `unityLogger` (an `ILogger` that filters by `LogType` and passes to an `ILogHandler`), `Logger`, `isDebugBuild` (false).
  `DrawLine`, `DrawRay`, `Break`, `DebugBreak` and `ClearDeveloperConsole` do nothing, and `developerConsoleEnabled` and `developerConsoleVisible` are stored.
  `UnityEngine.Assertions.AssertionException` is defined; there is no `Assert` class.
- `UnityEngine.CrashReportHandler.CrashReportHandler`: `SetUserMetadata(key, value)` (a null value removes the key; a null key throws) and `GetUserMetadata(key)`.
  The engine sends no crash reports, so the metadata stays in memory and goes nowhere.
- `UnityEngine.Profiling.Profiler`: `GetMonoHeapSizeLong()` (the .NET garbage collector's heap size), `GetMonoUsedSizeLong()` and `usedHeapSizeLong` (managed memory in use).
  These are the engine's choice of what the figures mean.
- `Unity.Profiling.ProfilerMarker`, `ProfilerCategory`, `ProfilerRecorder`: `ProfilerMarker` records nothing: `Begin`, `End` and `Auto` have no effect, and `Handle` is a number that is the same for every marker of one name.
  `ProfilerCategory` has a name, a color and an id, and the static categories.
  Every `ProfilerRecorder` is invalid because the engine publishes no markers or counters: it has no samples, reads 0, `Start`, `Stop`, `Reset` and `Dispose` do nothing, and `GetSample` throws `ArgumentOutOfRangeException`.
- `UnityEngine.Events.UnityEvent`, `UnityEvent<T0>` through `UnityEvent<T0, T1, T2, T3>`: `AddListener`, `RemoveListener` (removes every occurrence), `RemoveAllListeners`, `Invoke`, `GetPersistentEventCount`, `GetPersistentMethodName`, `GetPersistentTarget`, `GetPersistentListenerState`, `SetPersistentListenerState` and `GetValidMethodInfo`.
  Calls set in the editor load with the scene and run before runtime listeners, in authored order, with the event's arguments or their fixed one; a call whose state is `Off` is skipped.
  A listener added or removed during an invocation takes effect at the next one.
  `RemoveAllListeners` leaves the authored calls, as in Unity.
  Clones call their own copies of the targets.
  An exception a call throws stops the invocation and reaches the caller as itself.
  The `UnityAction` delegates for zero to four arguments are defined.

The value types are listed above with the members they define.
A Unity math member that is not in these rows is not defined, and a script that uses it does not compile.
