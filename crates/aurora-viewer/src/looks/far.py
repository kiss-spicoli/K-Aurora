# Makes far.json: every value the Reference leaves alone, moved away from
# reference.json. Run from this folder.
import json, re, struct
src = open('fixed.rs', encoding='utf8').read()
fixed = set(re.findall(r'"([^"]+)"', src.split('pub(crate) const FIXED')[1].split('];')[0]))
ref = json.load(open('reference.json', encoding='utf8'))
named = {
    'avatar_loading_mode': 1, 'loading_avatars': 1, 'adaptive_texture_loading': 1,
    'color_blindness_strength': 0.4, 'dlss_model': 1, 'dlss_rr_model': 1, 'fsr_quality': 3,
    'fsr_sharpness': 20, 'rt_quality': 1, 'rt_shadow_lamps': 16, 'projector_shadow_limit': 8,
    'autotune.impostor_distance': 32.0, 'dof.focus': 'Click', 'weather.aurora_colours': 'Violet',
    'weather.debris_kind': 'Paper', 'weather.precipitation': 'Snow', 'weather.quality': 'Low',
    'weather.fog_tier': 'Height', 'sea.shape.style': 'Ocean', 'sea.source': 'Mine',
    'water_effects.quality': 2, 'water_effects.wet_drying': 2,
}
def f32(x):
    # the value a setting holds after a round trip
    return struct.unpack('f', struct.pack('f', x))[0]
def move(path, v):
    if path in named: return f32(named[path]) if isinstance(named[path], float) else named[path]
    if isinstance(v, bool): return not v
    if isinstance(v, (int, float)):
        if isinstance(v, int): return int(v * 0.5) if v > 0.5 else v + 1
        return f32(v * 0.5 if v > 0.5 else v + 0.25)
    if isinstance(v, list) and v and isinstance(v[0], float): return [f32(round(x * 0.5, 3)) for x in v]
    return v
def walk(prefix, v, out):
    if prefix in fixed: return
    if isinstance(v, dict):
        for k, m in v.items():
            walk(f'{prefix}.{k}' if prefix else k, m, out)
        return
    moved = move(prefix, v)
    if moved == v: return
    node = out
    parts = [prefix] if prefix == 'camera.fov' else prefix.split('.')
    for p in parts[:-1]:
        node = node.setdefault(p, {})
    node[parts[-1]] = moved
out = {}
walk('', ref, out)
json.dump(out, open('far.json', 'w', encoding='utf8', newline='\n'), indent=2)
def count(v): return sum(count(m) for m in v.values()) if isinstance(v, dict) else 1
print(count(out))
