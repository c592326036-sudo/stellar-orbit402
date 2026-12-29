"""Generate the Cinema V5 deep-space orbital ring backdrop (web/assets/orbit-cosmos.jpg).

Synthesizes a 1920x1080 moody obsidian-indigo cosmos with a monumental dark metallic
orbital ring catching champagne-gold (#DFBA70) and platinum rim light on the upper-right,
plus calm dark negative space on the left/center for borderless serif typography.
Zero external network dependencies.
"""

from pathlib import Path
import numpy as np
from PIL import Image, ImageFilter

W, H = 1920, 1080
OUT = Path(__file__).resolve().parent.parent / "web" / "assets" / "orbit-cosmos.jpg"


def value_noise(h: int, w: int, grid_h: int, grid_w: int, rng: np.random.Generator) -> np.ndarray:
    grid = rng.random((grid_h + 1, grid_w + 1), dtype=np.float32)
    y = np.linspace(0, grid_h, h, endpoint=False, dtype=np.float32)
    x = np.linspace(0, grid_w, w, endpoint=False, dtype=np.float32)
    yi = np.floor(y).astype(np.int32)
    xi = np.floor(x).astype(np.int32)
    yf = y - yi
    xf = x - xi
    uy = yf * yf * (3.0 - 2.0 * yf)
    ux = xf * xf * (3.0 - 2.0 * xf)

    g00 = grid[yi[:, None], xi[None, :]]
    g10 = grid[yi[:, None], xi[None, :] + 1]
    g01 = grid[yi[:, None] + 1, xi[None, :]]
    g11 = grid[yi[:, None] + 1, xi[None, :] + 1]
    top = g00 + (g10 - g00) * ux[None, :]
    bot = g01 + (g11 - g01) * ux[None, :]
    return top + (bot - top) * uy[:, None]


def fbm(h: int, w: int, rng: np.random.Generator) -> np.ndarray:
    acc = np.zeros((h, w), dtype=np.float32)
    amp = 0.55
    for gh, gw in [(4, 7), (8, 14), (16, 28), (32, 56)]:
        acc += amp * value_noise(h, w, gh, gw, rng)
        amp *= 0.5
    acc = (acc - acc.min()) / (acc.max() - acc.min() + 1e-6)
    return acc


def main() -> None:
    rng = np.random.default_rng(4022026)

    # Normalized coordinates (aspect-corrected around center)
    yy, xx = np.mgrid[0:H, 0:W].astype(np.float32)
    xn = (xx - W * 0.5) / (H * 0.5)
    yn = (yy - H * 0.5) / (H * 0.5)

    # Base deep void gradient (#03040A -> subtle indigo depth on right horizon)
    img = np.zeros((H, W, 3), dtype=np.float32)
    img[:, :, 0] = 3.0
    img[:, :, 1] = 4.0
    img[:, :, 2] = 10.0

    # Subtle cosmic nebula clouds (deep indigo / slate blue / faint warm dust near ring)
    neb1 = fbm(H, W, rng)
    neb2 = fbm(H, W, rng)

    # Push energy toward bottom-right and far horizon so left/center stay tranquil
    right_mask = np.clip((xx / W - 0.12) * 1.15, 0.0, 1.0) ** 1.5
    horizon_glow = np.exp(-(((xn - 0.85) / 1.15) ** 2 + ((yn + 0.18) / 0.85) ** 2))
    lower_dust = np.exp(-(((xn - 0.35) / 1.35) ** 2 + ((yn - 0.72) / 0.58) ** 2))

    # Deep navy-indigo nebula
    indigo = (neb1 ** 1.6) * (0.65 * horizon_glow + 0.55 * lower_dust) * (0.45 + 0.55 * right_mask)
    img[:, :, 0] += indigo * 18.0
    img[:, :, 1] += indigo * 26.0
    img[:, :, 2] += indigo * 56.0

    # Very restrained champagne-bronze dust drift
    warm_dust = (neb2 ** 2.6) * np.exp(-(((xn - 0.82) / 0.72) ** 2 + ((yn + 0.02) / 0.62) ** 2))
    img[:, :, 0] += warm_dust * 48.0
    img[:, :, 1] += warm_dust * 34.0
    img[:, :, 2] += warm_dust * 18.0

    # Dark eclipsed planet limb tucked off right edge
    px, py, pr = 1.24, 0.18, 0.74
    pd = np.sqrt((xn - px) ** 2 + (yn - py) ** 2)
    planet_core = np.clip((pr - pd) / 0.018, 0.0, 1.0)
    # Atmospheric crescent rim facing upper-left key light
    ang_p = np.arctan2(yn - py, xn - px)
    sun_dir = -2.42  # upper-left light
    lit_p = np.clip(np.cos(ang_p - sun_dir), 0.0, 1.0) ** 2.1
    atmo_outer = np.exp(-((np.maximum(pd - pr, 0.0)) / 0.065) ** 1.45) * (pd >= pr - 0.02)
    atmo_inner = np.exp(-((np.abs(pd - pr)) / 0.008) ** 1.7)

    # Darken interior of planet cleanly (occludes distant stars/back nebula)
    img *= (1.0 - planet_core[:, :, None] * 0.94)
    # Delicate cool platinum + faint warm atmospheric arc
    img[:, :, 0] += (atmo_outer * 14.0 + atmo_inner * 92.0) * (0.28 + 0.72 * lit_p)
    img[:, :, 1] += (atmo_outer * 19.0 + atmo_inner * 86.0) * (0.28 + 0.72 * lit_p)
    img[:, :, 2] += (atmo_outer * 34.0 + atmo_inner * 78.0) * (0.28 + 0.72 * lit_p)

    # Monumental tilted elliptical orbital rings (classic precision hardware halo)
    cx, cy = 1.08, 0.12
    dx = xn - cx
    dy = yn - cy
    theta = np.deg2rad(-24.0)
    rx = dx * np.cos(theta) + dy * np.sin(theta)
    ry = -dx * np.sin(theta) + dy * np.cos(theta)

    # Primary glass-metallic ring
    a, b = 1.32, 0.34
    ed = np.sqrt((rx / a) ** 2 + (ry / b) ** 2)
    ring_ang = np.arctan2(ry / b, rx / a)

    # Determine back arc vs front arc relative to planet
    in_front = ry > -0.02
    visible_ring = np.where(in_front | (planet_core < 0.5), 1.0, 0.0).astype(np.float32)

    # Banded metallic ring profile
    band_main = np.exp(-((ed - 1.0) / 0.022) ** 2)
    band_body = np.exp(-((ed - 1.0) / 0.068) ** 2) * (0.55 + 0.45 * np.sin(ed * 210.0) ** 2)
    rim_outer = np.exp(-((ed - 1.028) / 0.0042) ** 2)
    rim_inner = np.exp(-((ed - 0.968) / 0.0038) ** 2)
    halo_ring = np.exp(-((ed - 1.0) / 0.13) ** 2)

    # Grazing specular champagne gold highlights on left/upper sweep
    spec1 = np.clip(np.cos(ring_ang - 2.35), 0.0, 1.0) ** 2.6
    spec2 = np.clip(np.cos(ring_ang + 2.65), 0.0, 1.0) ** 4.0
    spec_plat = np.clip(np.cos(ring_ang - 1.95), 0.0, 1.0) ** 6.0
    shimmer = (0.18 + 0.82 * spec1 + 0.45 * spec2) * visible_ring

    # Subtle dark glass occlusion body
    img *= (1.0 - np.clip(band_body * 0.45 * visible_ring, 0.0, 0.45)[:, :, None])

    # Ring golden rim (#DFBA70 / #F6E3B0) and platinum specular glint
    gold_energy = (rim_outer * 1.15 + rim_inner * 0.62 + band_main * 0.20) * shimmer
    halo_energy = halo_ring * (0.08 + 0.30 * spec1) * visible_ring
    plat_energy = rim_outer * spec_plat * 0.85 * visible_ring

    img[:, :, 0] += gold_energy * 223.0 + halo_energy * 165.0 + plat_energy * 244.0
    img[:, :, 1] += gold_energy * 186.0 + halo_energy * 138.0 + plat_energy * 246.0
    img[:, :, 2] += gold_energy * 112.0 + halo_energy * 92.0 + plat_energy * 251.0

    # Secondary razor-thin outer telemetry orbit line
    a2, b2 = 1.62, 0.45
    ed2 = np.sqrt((rx / a2) ** 2 + (ry / b2) ** 2)
    hair_orbit = np.exp(-((ed2 - 1.0) / 0.0024) ** 2) * visible_ring
    hair_fade = 0.08 + 0.38 * (np.clip(np.cos(ring_ang - 2.2), 0.0, 1.0) ** 1.8)
    img[:, :, 0] += hair_orbit * hair_fade * 223.0
    img[:, :, 1] += hair_orbit * hair_fade * 195.0
    img[:, :, 2] += hair_orbit * hair_fade * 136.0

    # Subtle faint specular starflare on the orbital crest
    fx_n, fy_n = 0.12, -0.34
    fd2 = (xn - fx_n) ** 2 + (yn - fy_n) ** 2
    flare = np.exp(-fd2 / 0.0014) * 0.65 + np.exp(-fd2 / 0.018) * 0.14
    flare_streak = np.exp(-(((yn - fy_n) / 0.0045) ** 2 + ((xn - fx_n) / 0.24) ** 2)) * 0.35
    img[:, :, 0] += (flare + flare_streak) * 245.0
    img[:, :, 1] += (flare + flare_streak) * 224.0
    img[:, :, 2] += (flare + flare_streak) * 182.0

    # Multi-scale pinpoint starfield (occluded behind planet core)
    star_layer = np.zeros((H, W, 3), dtype=np.float32)
    num_stars = 1400
    sx = rng.integers(0, W, num_stars)
    sy = rng.integers(0, H, num_stars)
    sb = rng.power(0.22, num_stars)  # mostly faint realistic dust stars
    # Warm/cool star temperature mix (strictly platinum & soft champagne, no neon)
    temp = rng.random(num_stars)
    for i in range(num_stars):
        x0, y0, br = int(sx[i]), int(sy[i]), float(sb[i])
        if planet_core[y0, x0] > 0.3:
            continue
        if temp[i] < 0.22:
            col = np.array([242.0, 214.0, 166.0], dtype=np.float32)  # champagne
        elif temp[i] < 0.55:
            col = np.array([235.0, 240.0, 250.0], dtype=np.float32)  # platinum
        else:
            col = np.array([190.0, 206.0, 238.0], dtype=np.float32)  # cool starlight
        amp = 28.0 + 175.0 * br
        star_layer[y0, x0] += col * amp
        if br > 0.82 and 1 <= x0 < W - 1 and 1 <= y0 < H - 1:
            star_layer[y0, x0 - 1] += col * amp * 0.32
            star_layer[y0, x0 + 1] += col * amp * 0.32
            star_layer[y0 - 1, x0] += col * amp * 0.32
            star_layer[y0 + 1, x0] += col * amp * 0.32

    # Tiny soft bloom on stars
    star_pil = Image.fromarray(np.clip(star_layer, 0, 255).astype(np.uint8), mode="RGB")
    star_bloom = np.asarray(star_pil.filter(ImageFilter.GaussianBlur(radius=1.8)), dtype=np.float32)
    img += star_layer * 0.72 + star_bloom * 0.48

    # Gentle left-side vignette so typography stays whisper-clean
    vignette = np.clip(1.0 - 0.32 * (xn ** 2 * 0.38 + yn ** 2 * 0.55), 0.55, 1.0)
    left_calm = np.clip(0.76 + 0.24 * (xx / W), 0.76, 1.0)
    img *= (vignette * left_calm)[:, :, None]

    # Delicate 35mm film grain (prevents dark banding)
    grain = rng.normal(0.0, 1.35, (H, W, 1)).astype(np.float32)
    img = np.clip(img + grain, 0.0, 255.0).astype(np.uint8)

    OUT.parent.mkdir(parents=True, exist_ok=True)
    Image.fromarray(img, mode="RGB").save(OUT, format="JPEG", quality=92, optimize=True, progressive=True)
    print(f"Saved {OUT} ({OUT.stat().st_size:,} bytes)")


if __name__ == "__main__":
    main()
