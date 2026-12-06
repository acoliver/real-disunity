using System.Runtime.CompilerServices;
using static UnityEngine.AnimatorControllerParameterType;

namespace UnityEngine;

/// <summary>Parameter definitions are shared with the controller; only live values belong to the Animator.</summary>
public partial class Animator
{
    private RuntimeAnimatorController? _controller;
    private AnimatorControllerParameter[] _definitions = [];
    // One slot per definition: integers directly, floats by bit representation, bools and triggers as 0 or 1.
    private int[] _parameterValues = [];

    public RuntimeAnimatorController? runtimeAnimatorController
    {
        get => _controller;
        set
        {
            if (ReferenceEquals(_controller, value)) return;
            _controller = value;
            ResetParameters(value?.ParameterDefinitions ?? []);
        }
    }

    public int parameterCount => Definitions.Length;
    public AnimatorControllerParameter[] parameters => Definitions.Select(p => p.Copy()).ToArray();
    public AnimatorControllerParameter GetParameter(int index) => Definitions[index].Copy();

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

    private AnimatorControllerParameter[] Definitions
    {
        get
        {
            // An override can change its base after being assigned to the Animator.
            var definitions = _controller?.ParameterDefinitions ?? [];
            if (!ReferenceEquals(_definitions, definitions)) ResetParameters(definitions);
            return _definitions;
        }
    }

    private void ResetParameters(AnimatorControllerParameter[] definitions)
    {
        _definitions = definitions;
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
        var definitions = Definitions;
        for (int i = 0; i < definitions.Length; i++)
        {
            var parameter = definitions[i];
            bool matches = key switch
            {
                int id => id == parameter.nameHash,
                string name => name == parameter.name,
                _ => false,
            };
            if (matches && parameter.type == type) return i;
        }
        if (logWarnings) Debug.LogWarning($"Animator.{command}({key}) was ignored: no parameter of type {type} matches", this);
        return -1;
    }
}
