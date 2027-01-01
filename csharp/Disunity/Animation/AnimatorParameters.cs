using System.Runtime.CompilerServices;
using static UnityEngine.AnimatorControllerParameterType;

namespace UnityEngine;

/// <summary>Parameter definitions are shared with the controller; only live values belong to the Animator.</summary>
public partial class Animator
{
    private RuntimeAnimatorController? _controller;
    // The controller handle this animator last wrote to the world, whether the
    // assignment was the same reference or a new one. A same-reference assignment
    // writes again when this handle no longer matches the registration.
    private ulong _writtenControllerHandle;
    private ParameterTable _parameterTable = ParameterTable.Empty;
    // One slot per definition: integers directly, floats by bit representation, bools and triggers as 0 or 1.
    private int[] _parameterValues = [];

    public RuntimeAnimatorController? runtimeAnimatorController
    {
        get => _controller;
        set
        {
            if (ReferenceEquals(_controller, value))
            {
                // The same controller reference may have changed data since this
                // animator last wrote it, so re-register and write again when the
                // handle this animator holds no longer matches the registration.
                // A controller without playback data writes 0 and stops playback,
                // the same result a different name-only controller gives.
                // Parameter values stay as they are.
                if (Handle != 0 && Disunity.Hosting.DisunityHost.IsLoaded)
                {
                    try
                    {
                        var registered = value is { HasPlaybackData: true } ? AnimatorWorld.RegisterController(value) : 0UL;
                        if (registered != _writtenControllerHandle)
                        {
                            AnimatorWorld.SetController(this, registered);
                            _writtenControllerHandle = registered;
                            AnimatorBehaviours.Set(this, AnimatorBehaviours.Copy(value));
                        }
                    }
                    catch (Disunity.Hosting.DisunityException error)
                    {
                        if (logWarnings) Debug.LogWarning($"Animator.runtimeAnimatorController was ignored: {error.Message}", this);
                    }
                }
                return;
            }
            var parameters = value?.Parameters ?? ParameterTable.Empty;
            if (Handle != 0 && Disunity.Hosting.DisunityHost.IsLoaded)
            {
                try
                {
                    // Name-only plans supply parameters but cannot keep a previous clip playing.
                    var registered = value is { HasPlaybackData: true } ? AnimatorWorld.RegisterController(value) : 0UL;
                    AnimatorWorld.SetController(this, registered);
                    _writtenControllerHandle = registered;
                }
                catch (Disunity.Hosting.DisunityException error)
                {
                    if (logWarnings) Debug.LogWarning($"Animator.runtimeAnimatorController was ignored: {error.Message}", this);
                    return;
                }
            }
            _controller = value;
            ResetParameters(parameters);
            AnimatorBehaviours.Set(this, AnimatorBehaviours.Copy(value));
        }
    }

    public int parameterCount => CurrentParameterTable.Definitions.Length;
    public AnimatorControllerParameter[] parameters
    {
        get
        {
            var definitions = CurrentParameterTable.Definitions;
            var copies = new AnimatorControllerParameter[definitions.Length];
            for (int i = 0; i < copies.Length; i++) copies[i] = definitions[i].Copy();
            return copies;
        }
    }
    public AnimatorControllerParameter GetParameter(int index) => CurrentParameterTable.Definitions[index].Copy();

    public float GetFloat(string name) => BitConverter.Int32BitsToSingle(ReadParameter(name, Float));
    public float GetFloat(int id) => BitConverter.Int32BitsToSingle(ReadParameter(id, Float));
    public int GetInteger(string name) => ReadParameter(name, Int);
    public int GetInteger(int id) => ReadParameter(id, Int);
    public bool GetBool(string name) => ReadParameter(name, Bool) != 0;
    public bool GetBool(int id) => ReadParameter(id, Bool) != 0;

    public void SetFloat(string name, float value) => WriteParameter(name, Float, BitConverter.SingleToInt32Bits(value));
    public void SetFloat(int id, float value) => WriteParameter(id, Float, BitConverter.SingleToInt32Bits(value));
    public void SetInteger(string name, int value) => WriteParameter(name, Int, value);
    public void SetInteger(int id, int value) => WriteParameter(id, Int, value);
    public void SetBool(string name, bool value) => WriteParameter(name, Bool, value ? 1 : 0);
    public void SetBool(int id, bool value) => WriteParameter(id, Bool, value ? 1 : 0);
    public void SetTrigger(string name) => WriteParameter(name, Trigger, 1);
    public void SetTrigger(int id) => WriteParameter(id, Trigger, 1);
    public void ResetTrigger(string name) => WriteParameter(name, Trigger, 0);
    public void ResetTrigger(int id) => WriteParameter(id, Trigger, 0);

    internal ParameterTable CurrentParameterTable
    {
        get
        {
            // Only an override can change its parameter table without a controller assignment.
            if (_controller is AnimatorOverrideController controller)
            {
                var table = controller.Parameters;
                if (!ReferenceEquals(_parameterTable, table)) ResetParameters(table);
            }
            return _parameterTable;
        }
    }

    private void ResetParameters(ParameterTable table)
    {
        _parameterTable = table;
        var definitions = table.Definitions;
        _parameterValues = definitions.Length == 0 ? [] : new int[definitions.Length];
        for (int i = 0; i < definitions.Length; i++)
        {
            var parameter = definitions[i];
            _parameterValues[i] = parameter.type switch
            {
                Float => BitConverter.SingleToInt32Bits(parameter.defaultFloat),
                Int => parameter.defaultInt,
                _ => parameter.defaultBool ? 1 : 0,
            };
        }
    }

    private int ReadParameter<TKey>(TKey key, AnimatorControllerParameterType type, [CallerMemberName] string command = "")
    {
        int index = FindParameter(key, type, command);
        return index < 0 ? 0 : _parameterValues[index];
    }

    private void WriteParameter<TKey>(TKey key, AnimatorControllerParameterType type, int value, [CallerMemberName] string command = "")
    {
        int index = FindParameter(key, type, command);
        if (index >= 0) _parameterValues[index] = value;
    }

    private int FindParameter<TKey>(TKey key, AnimatorControllerParameterType type, string command)
    {
        int index = CurrentParameterTable.FindSlot(key, type);
        if (index >= 0) return index;
        if (logWarnings) Debug.LogWarning($"Animator.{command}({key}) was ignored: no parameter of type {type} matches", this);
        return -1;
    }
}
