using System.Collections;
using System.Globalization;
using System.Reflection;
using System.Text;

namespace Demo.Core.Tests.Support;

/// <summary>Deterministic text form of a value, for comparing records that hold lists (TS toEqual).</summary>
public static class Dump
{
    public static string Of(object? value)
    {
        var sb = new StringBuilder();
        Write(sb, value);
        return sb.ToString();
    }

    private static void Write(StringBuilder sb, object? value)
    {
        switch (value)
        {
            case null: sb.Append("null"); break;
            case string s: sb.Append('"').Append(s).Append('"'); break;
            case bool b: sb.Append(b ? "true" : "false"); break;
            case Enum e: sb.Append(e.ToString()); break;
            case double d: sb.Append(d.ToString("R", CultureInfo.InvariantCulture)); break;
            case float f: sb.Append(f.ToString("R", CultureInfo.InvariantCulture)); break;
            case DateTimeOffset o: sb.Append(o.ToString("O", CultureInfo.InvariantCulture)); break;
            case DateTime t: sb.Append(t.ToString("O", CultureInfo.InvariantCulture)); break;
            case IFormattable f when value.GetType().IsPrimitive || value is decimal:
                sb.Append(f.ToString(null, CultureInfo.InvariantCulture)); break;
            case IDictionary dict:
                sb.Append('{');
                var first = true;
                foreach (DictionaryEntry entry in dict)
                {
                    if (!first) sb.Append(", ");
                    first = false;
                    sb.Append(entry.Key is string ks ? ks : Of(entry.Key)).Append(": ");
                    Write(sb, entry.Value);
                }
                sb.Append('}');
                break;
            case IEnumerable items:
                sb.Append('[');
                var firstItem = true;
                foreach (var item in items)
                {
                    if (!firstItem) sb.Append(", ");
                    firstItem = false;
                    Write(sb, item);
                }
                sb.Append(']');
                break;
            default:
                var type = value.GetType();
                sb.Append(type.Name).Append(" { ");
                var props = type.GetProperties(BindingFlags.Public | BindingFlags.Instance)
                    .Where(p => p.GetIndexParameters().Length == 0 && p.Name != "EqualityContract")
                    .OrderBy(p => p.MetadataToken);
                var firstProp = true;
                foreach (var p in props)
                {
                    if (!firstProp) sb.Append(", ");
                    firstProp = false;
                    sb.Append(p.Name).Append(" = ");
                    Write(sb, p.GetValue(value));
                }
                sb.Append(" }");
                break;
        }
    }
}
