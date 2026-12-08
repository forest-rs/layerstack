// Copyright Contributors to the MaterialX Project
// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0

//! Every `MaterialX` `<nodedef>` signature of the bundled libraries,
//! generated from `materialx/standard.mtlx`.

/// The port types `STANDARD_LIBRARY`'s type letters index, `a` first.
pub(super) static PORT_TYPES: &[&str] = &[
    "BSDF",
    "EDF",
    "VDF",
    "boolean",
    "color3",
    "color4",
    "displacementshader",
    "filename",
    "float",
    "integer",
    "lightshader",
    "material",
    "matrix33",
    "matrix44",
    "string",
    "surfaceshader",
    "vector2",
    "vector3",
    "vector4",
    "volumeshader",
];

/// The attribute names `STANDARD_LIBRARY`'s attribute letters index, `a` first.
pub(super) static ATTRIBUTE_NAMES: &[&str] = &[
    "#source",
    "colorspace",
    "default",
    "defaultgeomprop",
    "defaultinput",
    "doc",
    "enum",
    "enumvalues",
    "inherit",
    "nodegroup",
    "uifolder",
    "uimax",
    "uimin",
    "uiname",
    "uisoftmax",
    "uisoftmin",
    "uistep",
    "unit",
    "unittype",
    "value",
];

/// Every distinct attribute value, in order, each ending at its
/// `ATTRIBUTE_ENDS` offset: what `STANDARD_LIBRARY`'s attribute
/// indices spell.
pub(super) static ATTRIBUTE_VALUES: &str = "-1, -1, -1-1.0-1.0,-1.0,-1.000, 00, 0, 00, 0, 0, 00, 0, 0, 10, 0, 10, 10, 1, 20,00,0,00,0,0,00,0,0,10,10,1,20,1,2,30.00.0, 0.00.0, 0.0, 0.00.0, 0.0, 0.0, 0.00.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.00.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.00.0, 0.0, 0.0, 1.00.0, 0.0, 1.00.0, 0.0, 1.0, 0.00.0, 1.00.0, 1.0, 0.00.0, 1.0, 0.0, 0.00.0, 1.0, 1.00.0, 360.00.0,0.00.0,0.0,0.0, 0.0,0.0,0.0, 0.0,0.0,0.00.0,0.0,0.0,0.0, 0.0,0.0,0.0,0.0, 0.0,0.0,0.0,0.0, 0.0,0.0,0.0,0.00.003280.010.040.04, 0.04, 0.040.050.05, 0.050.10.1, 0.10.16, 0.16, 0.160.18, 0.18, 0.180.180000007153,0.419999986887,1.370000004770.183, 0.421, 1.3730.20.2, 0.20.250.25, 0.250.2722287, 0.6740818, 0.05368950.2722287,0.6740818,0.0536895, 0.2126,0.7152,0.0722, 0.2627,0.6780,0.0593, 0.2627,0.6780,0.05930.30.3, 0.3, 0.80.50.5, 0.50.5, 0.5, 0.50.5, 0.5, 0.5, 0.50.5, 0.5, 10.5, 0.5, 1.00.5, 2.00.657704, 0.498077, 0.2541070.7137, 0.7373, 0.45500.75, 0.750.80.8, 0.8, 0.70.8, 0.8, 0.80.8250.829444, 0.67032, 0.3499380.944, 0.776, 0.3730.9450, 0.7772, 0.37370.998, 0.981, 0.75111, -0.5, -0.51, 11, 1, 11, 1, 1, 01, 1, 1, 11,11,1,11,1,1,11.01.0, 0.0, 0.01.0, 0.0, 0.0,  0.0, 1.0, 0.0,  0.0, 0.0, 1.01.0, 0.0, 0.0, 0.01.0, 0.0, 0.0, 0.0,  0.0, 1.0, 0.0, 0.0,  0.0, 0.0, 1.0, 0.0,  0.0, 0.0, 0.0, 1.01.0, 0.5, 0.251.0, 0.5, 11.0, 1.01.0, 1.0, 1.01.0, 1.0, 1.0, 1.01.0,0.0,0.0, 0.0,1.0,0.0, 0.0,0.0,1.01.0,0.0,0.0,0.0, 0.0,1.0,0.0,0.0, 0.0,0.0,1.0,0.0, 0.0,0.0,0.0,1.01.0,1.01.0,1.0,1.01.31.41.51.5,1.5,1.51.551.61010.0100100.01000.022.020.02000.024.025633.03.42000007629,2.34999990463,1.769999980933.424, 2.346, 1.770360400400.05.05000.06.28318560.0648, 8800.09.091.0A BSDF node for Burley diffuse reflections.A BSDF node for Chiang hair shading model.A BSDF node for diffuse reflections.A BSDF node for pure diffuse transmission.A constructor node for the displacementshader type.A constructor node for the lightshader type.A constructor node for the surfaceshader type.A constructor node for the volumeshader type.A light shader node of 'directional' type.A light shader node of 'point' type.A light shader node of 'spot' type.A microfacet BSDF for the back-scattering properties of cloth-like materials.A node for additive blending of BSDF's.A node for additive blending of EDF's.A node for additive blending of VDF's.A node for adjusting the contribution of a BSDF with a weight.A node for adjusting the contribution of an EDF with a weight.A node for adjusting the contribution of an VDF with a weight.A reflection BSDF node based on a microfacet model and a Fresnel curve for conductors/metals.A reflection/transmission BSDF node based on a microfacet model and a Fresnel curve for dielectrics.A reflection/transmission BSDF node based on a microfacet model and a generalized Schlick Fresnel curve.A subsurface scattering BSDF for true subsurface scattering.Absorption ColorAbsorption RadiusAdditional roughness on top of specular roughness. Positive values blur refractions more than reflections, and negative values blur refractions less.Additional seed.Address Mode UAddress Mode VAdjust uniformity of Worley noise; for other noise types jitters the results.Adjusts the input color saturation level.Adjusts the noise frequency, with higher values producing smaller noise shapes. Default is (1,1).Adjusts the noise frequency, with higher values producing smaller noise shapes. Default is (1,1,1).AdvancedAlbedo Inversion MethodAlphaAlpha CutoffAlpha ModeAmount of sheen to add, per channel. When this node is used as top material in a stack, the more sheen is added, the less energy will be transmitted to the base material.Amount reflected by the surface in the normal direction. Also affects how the rays are bent by refraction.Amount to offset the surface normal.An EDF node for uniform emission.AnisotropicAnisotropyAnisotropy RotationAnisotropy StrengthAnisotropy of the medium's phase function, ranging from full backward scattering at -1 to forward scattering at 1. Only takes effect if the Scatter Color is non-null.Applies a gamma correction to the color.Artistic,ScientificAttenuation ColorAttenuation DistanceAutodesk standard surface shaderBaseBase ColorBase Diffuse RoughnessBase MetalnessBase WeightBase material, right under the top one.BitangentBleedBottomBrightness HighBrightness LowBworldCalculates anisotropic surface roughness from a dual surface roughness parameterization.Calculates anisotropic surface roughness from a scalar glossiness/anisotropy parameterization.Calculates anisotropic surface roughness from a scalar roughness/anisotropy parameterization.Calculates hair absorption from a color.Calculates hair absorption from melanin parameters.Calculates hair roughness for R, TT and TRT component.Cell StyleCenterClamp OutputClamp the output to the min and max output values.ClearcoatClearcoat GlossClearcoat NormalClearcoat RoughnessCoatCoat Affect ColorCoat Affect RoughnessCoat AnisotropyCoat ColorCoat DarkeningCoat Index of RefractionCoat NormalCoat RotationCoat RoughnessCoat TangentCoat WeightCoat normalColorColor (aka scattering albedo) of the medium, defines what proportion of the light hitting volumetric particles is scattered around by the phase function (as opposed to just absorbed), for each color channel. Only takes effect if the corresponding channel has a non-null density, in other words if the Absorption Color value for that channel is inferior to 1.Color 1Color 2Color being uniformly emitted in all directions above the surface.Color multiplier for external reflection. It should be used with parsimony, as a non-white value breaks physicality.Color multiplier for rays going inside the medium (covers external transmission and internal reflection). It should be used sparingly, as a non-white value breaks physicality. The preferred way to define the color of a dielectric is through the Interior attributes right below.Color multiplier for rays going inside the medium (covers external transmission and internal reflection). It should be used with parcimony, as a non-white value breaks physicality. The preferred way to define the color of a dielectric is through the Interior attributes right below.Color of the diffuse reflection.Color of the reflection from the diffuse and metallic base.Color of the specular reflection (controls the physical edge-tint for metals, and a non-physical overall tint for dielectrics).Color reflected by the surface at the grazing angle. Should be kept at 1,1,1 for most materials.Color reflected by the surface in the normal direction.Color tint on the specular reflection.Color tint on the transmitted light.CommonCompute Gooch shadingCompute the reflection vectorCompute the refraction vectorComputes anisotropic surface roughness as defined in the OpenPBR specification.Connect a mask here to apply a cutout pattern to your object. This is useful for cutouts like creating leaves and other thin, complex shapes. It can also be used as opacity for gray values for semi-opaque results when seen directly by the camera.Construct a surface shader from emission and transmission values.Constructs a VDF for pure light absorption.Constructs a VDF scattering light for a participating medium, based on the Henyey-Greenstein phase function.Constructs an EDF emitting light according to a measured IES light profile.Constructs an EDF emitting light inside a cone around the normal direction.Continuation RaysContrastContrast PivotControls color of the transparent base due to Beer's law volumetric absorption under the surface (reverts to a non-physical tint when transmission_depth is zero).Controls how strongly normals are considered in the subsurface computation. For path-traced sss (sssMode 0 and 1), the followTopology parameter reduces sss paths being blocked by backsides behind a surface, but also reduces sss from one side to another in convex regions such as ridges and ears. For diffusion sss (sssMode 2 and 3), the followTopology parameter reduces sss from one side to another in concave regions such as crevasses and wrinkles.Controls the color of light volumetrically scattered inside the transparent base. Suitable for materials with visually significant scattering such as honey, fruit juice, murky water, opalescent glass, or milky glass.Controls the depth of light bleed in the subsurface medium. Has the effect of increasing the distance light travels in the medium while preserving fine detail, compared to increasing the Mean Free Path.Controls the phase-function of subsurface scattering, where zero scatters light evenly, positive values scatter forwards, and negative values scatter backwards.Controls the roughness of the specular reflection in the layers below the clear-coat.Controls the saturation of diffuse reflection and subsurface scattering below the clear-coat.Convert boolean to shaderConvert color3 to shaderConvert color4  to shaderConvert float to shaderConvert integer to shaderConvert vector2 to shaderConvert vector4 to shaderConverts the artistic parameterization reflectivity and edge_color to  complex IOR values.Cool ColorCool colorCoverage weight of the thin-film. Use for materials such as multi-tone car paint or soap bubbles.Decides which albedo inversion methods is used. Pixar: Does the Pixar Path Traced SSS default albedo inversion. Chiang: Does Chiang's albedo inversion (with no dmfp remapping). The look is closer to Arnold Standard Surface randomwalk.Default ColorDefines how visible the top material is.Defines the amount of anisotropy, changing the co-tangent axis roughness from the original value to 1 (or to 0 with a negative value).Defines the balance between the two materials, ranging from 0 (Material 1 only) to 1 (Material 2 only). Can also be seen as a Material 2 over Material 1 mask.Defines the roughness in the co-tangent direction, giving anisotropic reflection if the value differs from the roughness parameter value. A negative value (the default) means use the original roughness value, i.e. no anisotropy. Density of flake coverage (0 = no flakes, 1 = full coverage).Depth-based presence value per flake for additional variation (0 for no flake).Diffuse ColorDiffuse Mean Free Path, expressed for each color channel in mm. Indicates on average how much the light travels under the surface before being scattered. The higher the value, the softer the result will be. If zero (black), which is the default value, the computation simplifies to a Lambertian reflection lobe with no subsurface scattering.Diffuse RoughnessDiffuse color (aka albedo), defining what ratio of light is reflected -- or transmitted -- for each color channel.Diffuse color (aka albedo), defining what ratio of light is reflected for each color channel.DiminishDirectionDispersionDispersion amount, describing how much the index of refraction varies across wavelengths.DisplacementDistance, in world space units, at which the Absorption Color is assumed to be reached. Can be used to control the rate of absorption.Distance,SolidDistribution function for light emission.Distribution function for surface emission.Distribution function for surface scattering.Edge ColorEmissionEmission ColorEmission LuminanceEmission distribution function for the medium.EmissiveEmissive ColorEmissive StrengthEnergy CompensationExposureExposure control for the light intensityExtinctionExtinction coefficient (often denoted by kappa), influencing how the reflected color curve evolves between its value in the normal direction (or 0 degree), and 1 when reaching 90 degrees. A null value does not deviate the curve at all.FilenameFilter TypeFirst BSDF.First EDF.First VDF.First material to add.First material to mix.Follow TopologyFractalFrame End ActionFrame OffsetFrame RangeFrequencyFresnel ModeFuzzFuzz ColorFuzz RoughnessFuzz WeightGainGammaGeometryGeometry ColorHeightHigher values makes light scatter predominantly forward under the surface, making the object look less diffuse and more transparent.HueHue HighHue LowIORIf the subsurface is enabled, Reflection: should be used when both the camera and the light are outside of the object. Reflection(with direct illumination): should be used when both the camera and the light are outside of the object. This mode also computes the direct illumination at the sss ray exit point. Transmission: should be used when the light is inside the object while the camera is outside. If true the surface is double-sided and represents an infinitely thin shell. Suitable for thin objects such as tree leaves or paper.If true the surface is double-sided and represents an infinitesimally thin shell. Suitable for extremely geometrically thin objects such as leaves or paper.ImageIncident vectorIndex of RefractionIndex of refractionIndex of refraction (often denoted by eta), defining the amount reflected by the surface in the normal direction, and how the rays are bent by refraction.Index of refraction (often denoted by eta), defining the amount reflected by the surface in the normal direction, and how the rays are bent by refraction. A separate value can be specified for each color channel, if desired.Index of refraction (often denoted by eta), defining the color reflected by the surface in the normal direction.Index of refraction for specular reflection.Index of refraction of the dielectric base.Index of refraction use to trigger cases of total internal reflections, when the paths are reaching the surface after having travelled under it. Can be used to avoid excessive glow in highly curved regions (corners, creases, ...).Indicates how much energy should be added to compensate for the loss inherent to the Oren-Nayar model, ranging from no compensation at all, to the expected energy from multiple scattering between the micro-facets. This prevents overly dark results when roughness is high.Indicates how the reflected color curve evolves between its value in the normal direction (or 0 degree), and 1 when reaching 90 degrees. Note that this color is unlikely to be reached, and just bends the curve towards it when reaching grazing angles. A null value does not deviate the curve at all.Initial randomization seed.Inner cone angle.InputInput ColorInput geometric normalInput geometric tangentInput geometric tangent for coat layerInput normal for clear-coat layerInput normal for coat layerInteriorInterior volume absorption color. It is defined as the negative logarithm of the extinction coefficient, with values between 0 and 1, such that the object itself and its shadows are tinted proportionally. If set to 1, there is no absorption, and if set to 0, the object will be completely opaque. Note that for single scattering to kick in, the value must be inferior to 1. This value will also act as coating color, when this node is used as top layer in a stack.Interior volume absorption color. It is defined as the negative logarithm of the extinction coefficient, with values between 0 and 1, such that the object itself and its shadows are tinted proportionnally. If set to 1, there is no absorption, and if set to 0, the object will be completely opaque. Note that for single scattering to kick in, the value must be inferior to 1. This value will also act as coating color, when this node is used as the top material in a layer node.IridescenceIridescence Index of RefractionIridescence ThicknessJitterLacunarityLama SSSLama conductorLama dielectricLama emissionLama generalized schlickLama iridescenceLama sheenLayerLayer a BSDF over a VDF describing the interior media.Layer two BSDF's with vertical layering.LeftLength scale of the subsurface scattering mean free path.LiftLight DirectionLight color.Light decay exponent. Defaults to 2 for quadratic decay.Light intensity.Light source direction.Light source position.Light vector in world spaceLinearly increase or decrease the color contrast.Linearly scales the amount of dispersion.Longitude OffsetMainMaterial 1Material 2Material BackMaterial BaseMaterial FrontMaterial TopMaterial used for the top slab. If not set, the base material will be used by itself.Material used on the back side (as defined by the geometric normal).Material used on the front side (as defined by the geometric normal).Max. ThicknessMaximumMaximum thin film thickness in nanometers, driving the iridescent effect.Menu to select the type of noise: Perlin, Cell, Worley, or Fractal. Default is Perlin.MetallicMetalnessMicro-facet distribution (Oren-Nayar) roughness.Micro-facet distribution roughness.Min. ThicknessMinimumMinimum thin film thickness in nanometers, driving the iridescent effect.Mix two BSDF's according to an input mix amount.Mix two EDF's according to an input mix amount.Mix two VDF's according to an input mix amount.Mixing weight, range [0, 1].Mixture weight between the transparent and opaque dielectric base. The greater the value the more transparent the material.Mixture weight which dials the opaque dielectric base between diffuse reflection and subsurface scattering. A value of 1.0 indicates full subsurface scattering and a value 0 for diffuse reflection only.ModeModifies an EDF with a directional factor.Modulates the physical coat darkening effect.Multiplier for the light intensityMultiplier increases lighter color values, leaving black values unchanged.Multiplier on the intensity of the diffuse reflection.Multiplier on the intensity of the reflection from the diffuse and metallic base.Multiplier on the intensity of the specular reflection.Multiplier which increases or decreases color brightness by 2^value.Multiplies the radius, to adjust its scale to the scene at hand. If zero, the computation simplifies to a Lambertian reflection lobe with no subsurface scattering.Multiplies the specular reflectivity.ND_UsdUVTexture_23ND_standard_surface_surfaceshader_100NobjectNoise TypeNormalNworldOPAQUE, MASK, BLENDOcclusionOctavesOffsetOffset surface normal; connect this to a shader's 'normal' input.OpacityOpacity ModeOpacity ThresholdOpenPBR Surface Shading ModelOption to make the surface thin-walled.Outer cone angle.Output MaxOutput MinOverall color multiplier. It should be used with parsimony, as a non-white value breaks physicality. The preferred way to define the color of a conductor is through the Fresnel attributes right below.Overrides the surface tangent as the anisotropy direction.Path-traced Davis,Path-traced exponential,Diffusion Burley,Diffusion Burley (mean free path)Perlin,Cell,Worley,FractalPhysical Abbe number of the dielectric medium, describing how much the dielectric index of refraction varies across wavelengths.Pivot value around which contrast applies. This value will not change as contrast is adjusted.Pixar,ChiangPobjectPost ProcessRR,T,RTRGB multiplier to subsurface_radius, giving the per-channel scattering mean-free-paths.RadiusRaise the dark color values, leaving the white values unchanged.Random value per flake for additional variation (0 for no flake).Reflection TintReflection,Transmission,Reflection(with direct illumination)ReflectivityReflectivity 90ReflectivityProfileRelative ThicknessRelative thin film thickness in the range from 0 to 1 will be scaled to the minimum and maximum thickness, respectively.Returns the radiant emittance of a blackbody radiator with the given temperature.RightRotates the anisotropy direction (possibly overridden by the previous attribute) around the normal, from 0 to 360 degrees.Rotates the color hue, with values wrapping at 0-1 boundaries.RotationRotation of the axis of specular anisotropy around the surface normal.RoughnessRoughness of the diffuse reflection. Higher values cause the surface to appear flatter and darker.Roughness of the diffuse reflection. Higher values cause the surface to appear flatter.Roughness of the flake normal distribution.Roughness of the sheen effect. Very rough sheen can be used to create a rough diffuse look (when combined with a diffuse node by a layer or mix).SRT, TRSSSSSaturationSaturation HighSaturation LowScalar displacement amount along the surface normal direction.Scalar to adjust the height amount.Scalar weight for the subsurface radius value.ScaleScale factor for the displacement vectorScaling weight.Scatter AnisotropyScatter ColorScattering coefficient of the interior medium. Suitable for a large body of liquid or one that is fairly thick, such as an ocean, honey, ice, or frosted glass.Second BSDF.Second EDF.Second VDF.Second material to add.Second material to mix.SeedSelects what method should be used to compute sub-surface scattering. The first two options are path-traced variants, with different attenuation strategies applied to the path. The second two are traditional diffusion models. The first Diffusion Burley expects a diffuse mean free path in mm (the average length of a path measured from its entry and exit points after subsurface scattering interactions). The second Diffusion Burley uses mean free path in mm (the average distance that a photon travels in a subsurface volume, which is 1/sigma_t, where sigma_t is the extinction coefficient).Sets the style of cell used when Noise Type is set to Worley.Shading normal, typically defined by bump or normal mapping. Defaults to the smooth surface normal if not set.SheenSheen ColorSheen RoughnessSheen TintShift the noise in 2d space. Default is (0,0).Shift the noise in 3d space. Default is (0,0,0).ShininessSize of individual flakes.Spec TransSpecifies how metallic the base material appears (dials the base from pure dielectric to pure metal).Specifies how metallic the material appears. At its maximum, the surface behaves like a metal, using fully specular reflection and complex fresnel.Specifies the distance light travels inside the material before its becomes exactly the transmission color according to Beer's law.Specifies the distance light travels inside the transparent base before it becomes exactly the transmission_color according to Beer's law.Specifies trace subset for inclusion/exclusion when struck by a ray indirectly.SpecularSpecular AnisotropySpecular ColorSpecular Index of RefractionSpecular IntensitySpecular PowerSpecular RotationSpecular RoughnessSpecular TintSpecular WeightSubsetSubsurfaceSubsurface AnisotropySubsurface ColorSubsurface DistanceSubsurface RadiusSubsurface Radius ScaleSubsurface ScaleSubsurface WeightSurface bitangent vector, defaults to the current world-space bitangent vector.Surface cutout opacitySurface cutout opacity.Surface emission amount.Surface emission color.Surface normalSurface normal; defaults to the current world-space normal.Surface tangent vector, defaults to the current world-space tangent vector.Surface transmission amount.Surface transmission color.Switches the Fresnel between Artistic and Scientific parameters. The Artistic mode offers reflectivity in the normal direction and reflectivity90 at the grazing angle. The Scientific mode provides an index of refraction for each rgb component. Note that IOR is only used to calculate the reflectivity value used by the Schlick approximation. When reflectivity90 is 1, then both modes achieve identical results, as one can be mapped to the other.Switches the Fresnel parameterization between Artistic and Scientific mode. The Artistic mode offers a scalar value defining the reflectivity in the normal direction. The Scientific mode proposes an index of refraction. Both parameterizations can achieve identical results, as one can be mapped to the other.TangentTangent InputTexture CoordinatesThe BSDF to scale.The Disney Principled BSDFThe EDF to scale.The VDF to scale.The amount of directional bias, or anisotropy, of the clear-coat layer.The amount of directional bias, or anisotropy, of the scattering.The amount of directional bias, or anisotropy, of the volumetric scattering in the transparent base.The amount of emitted incandescent light.The amount of emitted light, as a luminance in nits.The blend between diffuse reflection and subsurface scattering. A value of 1.0 indicates full subsurface scattering and a value 0 for diffuse reflection only.The color of the clear-coat layer's transparency, due to absorption in the coat.The color of the clear-coat layer's transparency.The color of the emitted light.The color of the fuzz layer.The color of the sheen layer.The color of the subsurface scattering effect.The computed flake normal (base normal if no flake present).The direction of subsurface scattering. 0 scatters light evenly, positive values scatter forward and negative values scatter backward.The directional bias of reflected and transmitted light resulting in materials appearing rougher or glossier in certain directions.The directional bias of the roughness of the clear-coat layer, resulting in increasingly stretched highlights along the coat tangent direction.The directional bias of the roughness of the metal/dielectric base, resulting in increasingly stretched highlights along the tangent direction.The exponential scale between successive octaves of Fractal noise. Default is 2.0.The first color used in the checkerboard pattern.The highest values fit to the noise. Default is 1.0.The index of refraction of the clear-coat layer.The index of refraction of the medium surrounding the material.The index of refraction of the thin-film.The input 2d space. Default is the first texture coordinates.The input 3d space. Default is position in object-space.The input color to be adjusted.The inverse of the exponent to use for Schlick.The lowest values fit to the noise. Default is 0.0.The maximum output value.The mean free path. The distance which light can travel before being scattered inside the surface.The minimum output value.The number of octaves of Fractal noise to be generated. Default is 3.The observed reflection color of the subsurface scattering medium.The offset of the checkerboard pattern along each axis. Default is (0, 0).The opacity of the entire material.The presence weight of a fuzz layer that can be used to approximate microfibers, for fabrics such as velvet and satin as well as dust grains.The presence weight of a reflective clear-coat layer on top of the material. Use for materials such as car paint or an oily layer.The rate at which noise amplitude is diminished for each octave of Fractal noise. Default is 0.5.The rotation of the anisotropic effect of the clear-coat layer.The roughness of the clear-coat reflections. The lower the value, the sharper the reflection.The roughness of the fuzz layer.The roughness of the sheen layer.The roughness of the specular reflection. Lower numbers produce sharper reflections, higher numbers produce blurrier reflections.The second color used in the checkerboard pattern.The thickness of the thin film layer on a surface. Use for materials such as multitone car paint or soap bubbles (in nanometers).The thickness of the thin-film layer on the base (in micrometers).The tiling of the checkerboard pattern along each axis, with higher values producing smaller squares. Default is (8, 8).The weight of a reflective clear-coat layer on top of the material. Use for materials such as car paint or an oily layer.The weight of a sheen layer that can be used to approximate microfibers or fabrics such as velvet and satin.ThicknessThickness of the top slab. It is only relevant for interior effects associated with the top material, such as absorption. If the top material is itself a layer node, this value is passed on to its base component. And if the top material is a mix or add, this value is passed on to both child materials.Thin FilmThin Film Index of RefractionThin Film ThicknessThin Film WeightThin WalledThin film index of refraction, driving the iridescent effect.This is the multiplier that converts between millimeters and scene units. Both mean free path and diffuse mean free path are specified in millimeters and this parameter is used for the unit conversion. The default value of 0.00328 converts millimeters to feet. For centimeter scene units, this would be 0.1, for meters it would be 0.001 etc.TintTopTop MixTop ThicknessTranslucent color (aka albedo), defining what ratio of light is transmitted for each color channel.TransmissionTransmission AnisotropyTransmission ColorTransmission DepthTransmission DispersionTransmission Dispersion Abbe NumberTransmission Dispersion ScaleTransmission RoughnessTransmission ScatterTransmission TintTransmission WeightTransmission of light through the surface for materials such as glass or water. The greater the value the more transparent the material.TworldUV OffsetUV TilingUV0Unique identifier for each flake (0 for no flake).Unit LengthUsdPreviewSurface shaderUse Specular WorkflowVector displacement in (dPdu, dPdv, N) tangent/normal space.View DirectionVolumeVolume distribution function for the medium.VworldWarm ColorWarm colorWeight 1Weight 2Weight of the first material.Weight of the second material.When enabled, ignores internal geometry and jumps to the last surface.Worley Cell StyleX,Y,Zacescg, rec709, rec2020, rec2100adjustmentangleapplicationbgblack,clamp,periodic,mirrorboxbox,gaussianchannelclosest,linear,cubiccolortransformcompositingconditionalconstantconstant from d'Eon et al. 2011, converted to color via exp(-c)constant,clamp,periodic,mirrorconty_kullaconty_kulla, zeltnerconvolution2ddegreedistancefalsegeometricggxglTF PBRinin1in2inylibraries/bxdf/disney_principled.mtlxlibraries/bxdf/gltf_pbr.mtlxlibraries/bxdf/lama/lama_add.mtlxlibraries/bxdf/lama/lama_conductor.mtlxlibraries/bxdf/lama/lama_dielectric.mtlxlibraries/bxdf/lama/lama_diffuse.mtlxlibraries/bxdf/lama/lama_emission.mtlxlibraries/bxdf/lama/lama_generalized_schlick.mtlxlibraries/bxdf/lama/lama_iridescence.mtlxlibraries/bxdf/lama/lama_layer.mtlxlibraries/bxdf/lama/lama_mix.mtlxlibraries/bxdf/lama/lama_sheen.mtlxlibraries/bxdf/lama/lama_sss.mtlxlibraries/bxdf/lama/lama_surface.mtlxlibraries/bxdf/lama/lama_translucent.mtlxlibraries/bxdf/open_pbr_surface.mtlxlibraries/bxdf/standard_surface.mtlxlibraries/bxdf/translation/open_pbr_to_standard_surface.mtlxlibraries/bxdf/translation/standard_surface_to_gltf_pbr.mtlxlibraries/bxdf/translation/standard_surface_to_open_pbr.mtlxlibraries/bxdf/translation/standard_surface_to_usd.mtlxlibraries/bxdf/usd_preview_surface.mtlxlibraries/cmlib/cmlib_defs.mtlxlibraries/lights/lights_defs.mtlxlibraries/nprlib/nprlib_defs.mtlxlibraries/pbrlib/pbrlib_defs.mtlxlibraries/stdlib/genosl/stdlib_genosl_impl.mtlxlibraries/stdlib/stdlib_defs.mtlxlightlin_rec709linearlinear,smooth,stepmaterialmathmodel,object,worldnanometernormalnprobjectorganizationpbrperiodicproceduralprocedural2dprocedural3dshaderstandard,radial,circular,boxtexcoordtexture2dtexture3dtranslationtransparent,presencetrueworld";

/// Where each of `ATTRIBUTE_VALUES` ends.
pub(super) static ATTRIBUTE_ENDS: &[u16] = &[
    0, 10, 14, 28, 29, 33, 40, 50, 60, 67, 71, 78, 81, 86, 93, 100, 103, 108, 115, 118, 126, 139,
    157, 200, 278, 296, 309, 327, 335, 348, 366, 379, 389, 396, 433, 499, 506, 510, 514, 530, 534,
    544, 547, 555, 571, 587, 630, 649, 652, 660, 664, 674, 705, 800, 803, 816, 819, 827, 840, 858,
    869, 882, 890, 918, 940, 950, 953, 966, 979, 984, 1011, 1030, 1052, 1071, 1072, 1085, 1089,
    1096, 1106, 1116, 1119, 1124, 1131, 1134, 1147, 1192, 1210, 1291, 1305, 1316, 1324, 1337, 1355,
    1392, 1458, 1465, 1476, 1479, 1482, 1485, 1496, 1500, 1503, 1505, 1509, 1512, 1517, 1523, 1524,
    1527, 1531, 1537, 1541, 1544, 1545, 1548, 1589, 1608, 1611, 1614, 1619, 1622, 1628, 1636, 1640,
    1642, 1646, 1651, 1654, 1658, 1701, 1743, 1779, 1821, 1872, 1916, 1962, 2007, 2049, 2085, 2120,
    2197, 2236, 2274, 2312, 2374, 2436, 2498, 2591, 2691, 2795, 2855, 2871, 2888, 3037, 3053, 3067,
    3081, 3158, 3199, 3296, 3395, 3403, 3426, 3431, 3443, 3453, 3623, 3729, 3765, 3798, 3809, 3819,
    3838, 3857, 4023, 4063, 4082, 4099, 4119, 4151, 4155, 4165, 4187, 4201, 4212, 4251, 4260, 4265,
    4271, 4286, 4300, 4306, 4394, 4488, 4581, 4621, 4672, 4726, 4736, 4742, 4754, 4804, 4813, 4828,
    4844, 4863, 4867, 4884, 4905, 4920, 4930, 4944, 4968, 4979, 4992, 5006, 5018, 5029, 5040, 5045,
    5403, 5410, 5417, 5483, 5599, 5876, 6158, 6190, 6249, 6376, 6472, 6527, 6565, 6601, 6607, 6628,
    6657, 6686, 6765, 7011, 7076, 7119, 7227, 7302, 7377, 7394, 7402, 7416, 7578, 8027, 8243, 8445,
    8605, 8690, 8783, 8808, 8832, 8857, 8880, 8905, 8930, 8955, 9045, 9055, 9065, 9162, 9396, 9409,
    9449, 9583, 9741, 9970, 10031, 10110, 10123, 10464, 10481, 10595, 10688, 10696, 10705, 10715,
    10804, 10816, 10950, 10964, 11005, 11048, 11093, 11103, 11111, 11125, 11143, 11189, 11197,
    11211, 11228, 11247, 11255, 11295, 11305, 11540, 11548, 11559, 11570, 11580, 11590, 11612,
    11634, 11649, 11656, 11672, 11684, 11695, 11704, 11716, 11720, 11730, 11744, 11755, 11759,
    11764, 11772, 11786, 11792, 11924, 11927, 11935, 11942, 11945, 12348, 12480, 12636, 12641,
    12656, 12675, 12694, 12848, 13072, 13184, 13228, 13271, 13501, 13772, 14070, 14097, 14114,
    14119, 14130, 14152, 14175, 14213, 14246, 14273, 14281, 14745, 15222, 15233, 15264, 15285,
    15291, 15301, 15309, 15323, 15338, 15351, 15375, 15391, 15401, 15406, 15460, 15500, 15504,
    15561, 15565, 15580, 15592, 15648, 15664, 15687, 15709, 15736, 15785, 15826, 15842, 15846,
    15856, 15866, 15879, 15892, 15906, 15918, 16003, 16071, 16140, 16154, 16161, 16234, 16320,
    16328, 16337, 16385, 16420, 16434, 16441, 16514, 16562, 16609, 16656, 16684, 16807, 17009,
    17013, 17055, 17100, 17134, 17208, 17262, 17343, 17398, 17466, 17629, 17666, 17684, 17721,
    17728, 17738, 17744, 17750, 17769, 17778, 17785, 17791, 17856, 17863, 17875, 17892, 17921,
    17960, 17977, 17987, 17997, 18197, 18255, 18347, 18373, 18501, 18595, 18607, 18614, 18626,
    18627, 18633, 18720, 18726, 18790, 18855, 18870, 18930, 18942, 18957, 18976, 18994, 19114,
    19195, 19200, 19322, 19384, 19392, 19462, 19471, 19569, 19656, 19699, 19844, 19852, 19855,
    19865, 19880, 19894, 19956, 19991, 20037, 20042, 20082, 20097, 20115, 20128, 20287, 20299,
    20310, 20321, 20344, 20367, 20371, 20963, 21024, 21134, 21139, 21150, 21165, 21175, 21221,
    21269, 21278, 21304, 21314, 21415, 21562, 21693, 21831, 21910, 21918, 21937, 21951, 21979,
    21997, 22011, 22028, 22046, 22059, 22074, 22080, 22090, 22111, 22127, 22146, 22163, 22186,
    22202, 22219, 22298, 22320, 22343, 22367, 22390, 22404, 22463, 22538, 22566, 22593, 23038,
    23346, 23353, 23366, 23385, 23403, 23429, 23446, 23463, 23534, 23599, 23699, 23740, 23792,
    23950, 24030, 24079, 24110, 24138, 24167, 24213, 24273, 24407, 24538, 24681, 24824, 24906,
    24955, 25007, 25055, 25118, 25159, 25220, 25276, 25307, 25354, 25405, 25430, 25528, 25553,
    25622, 25688, 25762, 25797, 25938, 26068, 26165, 26228, 26321, 26353, 26386, 26515, 26565,
    26694, 26760, 26880, 27001, 27109, 27118, 27420, 27429, 27458, 27477, 27493, 27504, 27565,
    27906, 27910, 27913, 27920, 27933, 28032, 28044, 28067, 28085, 28103, 28126, 28161, 28190,
    28212, 28232, 28249, 28268, 28404, 28410, 28419, 28428, 28431, 28481, 28492, 28516, 28537,
    28597, 28611, 28617, 28661, 28667, 28677, 28687, 28695, 28703, 28732, 28762, 28832, 28849,
    28854, 28886, 28896, 28901, 28912, 28914, 28941, 28944, 28956, 28963, 28983, 28997, 29008,
    29019, 29027, 29090, 29120, 29131, 29151, 29164, 29170, 29178, 29183, 29192, 29195, 29203,
    29205, 29208, 29211, 29214, 29251, 29279, 29312, 29351, 29391, 29428, 29466, 29515, 29556,
    29591, 29624, 29659, 29692, 29729, 29770, 29806, 29842, 29902, 29962, 30022, 30077, 30116,
    30147, 30180, 30213, 30246, 30293, 30326, 30331, 30341, 30347, 30365, 30373, 30377, 30395,
    30404, 30410, 30413, 30419, 30431, 30434, 30442, 30452, 30464, 30476, 30482, 30510, 30518,
    30527, 30536, 30547, 30567, 30571, 30576,
];

/// Every `<nodedef>` of the bundled `MaterialX` libraries, by node,
/// in the packed form `super::standard_library` reads.
pub(super) static STANDARD_LIBRARY: &str = r"@LamaAdd
=material1 material2 weight1 weight2|out
ND_lama_add_bsdf 0aaiia 1.0*	aAxjBZ,f4yn6F,f7xn6G,fANl1Lm0JnALt1L,fAOl1Lm0JnAMt0J
ND_lama_add_edf 0bbiib 1.0*	aAxjBZ,f4yn6F,f7xn6G,fANl1Lm0JnALt1L,fAOl1Lm0JnAMt0J
@LamaConductor
=tint fresnelMode IOR extinction reflectivity edgeColor roughness normal anisotropy anisotropyDirection anisotropyRotation|out
ND_lama_conductor 0ejrreeiriria 1.0*	aAyf5sjBZ,f79k6En9pt1F,f8kg2rh0Gk6En56t04,f5Uk6En5Kt0k,f4sk6En4rt1s,f3kk6En7Qt1A,f5Zk6En4gt12,f6Vk6El1Lm0Jn7bt0g,d6vf82k6En6u,f4Mk2ml1Lm02n2mt0J,dA6f7Ak2mn4X,f7Xk2mn7Zo1Lp0Jt0J
@LamaDielectric
=reflectionTint transmissionTint fresnelMode IOR reflectivity roughness normal anisotropy direction rotation absorptionColor absorptionRadius scatterColor scatterAnisotropy|out
ND_lama_dielectric 0eejiiiririeieia 1.0*	aAzf5tjBZ,f3dk6En7Ot1T,f3fk6EnA3t1T,f8lg2rh0Gk6En56t04,f5Sk6El1rm1Ln5Kt1b,f2ik6El1Lm0Jn7Qo0op0Jt0c,f6Vk6El1Lm0Jn7bt0g,d6vf82k6En6u,f4Mk2ml1Lm02n2mt0J,dA6f7Ak2mn4X,f7Xk2mn7Zo1Lp0Jt0J,f5lk5jn2St1T,f4bk5jm0Jn2Tt1L,f3Zk5jn7st0L,f2pk5jl1Lm02n7rt0J
@LamaDiffuse
=color roughness normal energyCompensation|out
ND_lama_diffuse 0eiria 1.0*	aB0jBZ,f4Vn3Yt0j,f6Ul1Lm0Jn7bt0J,d6vf82n6u,f5Yk2cl1Lm0Jn4ot1L
@LamaEmission
=color|out
ND_lama_emission 0eb 1.0*	aB1f5ujBZ,f3ck6En3Yt0L
@LamaGeneralizedSchlick
=reflectionTint transmissionTint fresnelMode IOR reflectivity reflectivity90 reflectivityProfile roughness normal anisotropy anisotropyDirection anisotropyRotation absorptionColor absorptionRadius scatterColor scatterAnisotropy|out
ND_lama_generalized_schlick 0eejreeiiririeieia 1.0*	aB2f5vjBZ,f3dk6En7Ot1T,f3ek6EnA3t1T,f8kg2rh0Gk6En56t04,f5Tk6En5Kt1c,f3kk6En7Qt0d,f3jk6En7Rt1T,f9Jk6El1Lm0Jn7St0m,f6Vk6El1Lm0Jn7bt0g,d6vf82k6En6u,f4Ok2ml1Lm02n2mt02,dA6f7Ak2mn4X,f7Xk2mn7Zo1Lp0Jt0J,f5kk5jn2St1T,f4bk5jm0Jn2Tt1L,f3Zk5jn7st0L,f2pk5jl1Lm02n7rt0J
@LamaIridescence
=roughness anisotropy anisotropyDirection anisotropyRotation relativeFilmThickness minFilmThickness maxFilmThickness filmIOR|out
ND_lama_iridescence 0iiriiiiia 1.0*	aB3f5wjBZ,f6Vk6El1Lm0Jn7bt0b,f4Mk2ml1Lm02n2mt0J,dA6f7Ak2mn4X,f7Xk2mn7Zo1Lp0Jt0J,f7Uk6El1Lm0Jn7Tt0u,f6Yk6Em0Jn6Wo1jp0Jt1w,f6Qk6Em0Jn6Oo1jp0Jt23,f9nk6Em0Jn5Ko1rp1Lt1Z
@LamaLayer
=materialTop materialBase topMix topThickness|out
ND_lama_layer_bsdf 0aaiia 1.0*	aB4jBZ,f6Ln6K,f30n6I,f4Ll1Lm0Jn9rt1L,f9hm0Jn9st0J
@LamaMix
=material1 material2 mix|out
ND_lama_mix_bsdf 0aaia 1.0*	aB5jBZ,f4zn6F,f7yn6G,f4Nl1Lm0Jt0J
ND_lama_mix_edf 0bbib 1.0*	aB5jBZ,f4zn6F,f7yn6G,f4Nl1Lm0Jt0J
@LamaSSS
=color normal sssRadius sssScale sssMode sssIOR sssAnisotropy sssBleed sssFollowTopology sssSubset sssContinuationRays sssUnitLength mode albedoInversionMethod|out
ND_lama_sss 0ereijiiiiojijja 1.0*	aB7f5rjBZ,f4Uk6En3Yt0j,d6vf82k6En6u,f4Sk7hn7Lt0L,f6ok7hm0Jn7ot1L,f80g7Bh0Ik6En6ft04,f5Xk7hm1Ln5Ko1lp1Lt1L,f5Gk7hl1Lm0Jn2mt0J,f44k7hl1Lm0Jn32t0J,f42k7hl1Lm0Jn50t0J,f8Gk7hn8Rt00,fAPk7hn3yt04,f9ok7hnABt0a,f5Lg7Ph0Hk2cn6ft04,f4Jg7Fh0Gk2cn2dt04
@LamaSheen
=color roughness normal|out
ND_lama_sheen 0eira 1.0*	aB6f5xjBZ,f2hk6En3Yt1F,f7fk6El1Lm0Jn7bt0g,d6vf82k6En6u
@LamaSurface
=materialFront materialBack presence|out
ND_lama_surface 0aail 1.0*	aB8jBZ,f6Nn6J,f6Mn6H,f3st1L
@LamaTranslucent
=color roughness normal energyCompensation|out
ND_lama_translucent 0eiria 1.0*	aB9jBZ,f9tn3Yt0j,f6Ul1Lm0Jn7bt0J,d6vf82n6u,f5Yk2cl1Lm0Jn4ot1L
@UsdPreviewSurface
=diffuseColor emissiveColor useSpecularWorkflow specularColor metallic roughness clearcoat clearcoatRoughness opacity opacityMode opacityThreshold ior normal displacement occlusion|out
^p 0eejeiiiiijiiriip 2.6*	aBGfACjBZ,l1Jm0Dn4Rt0j,m0Dn4mo1Jt06,l1Cm04nADq1Ct04,l1Jm0Dn8Jt06,l1Lm0Jn6St04,l1Lm0Jn7bt0u,l1Lm0Jn3Ht04,l1Lm0Jn3Kt0b,l1Lm0Jn71t1C,gBkh0Gn72t04,l1Lm0Jn73t04,m0Jn5Qo1rp1Lt1b,l1Ym03n6ut09,n4at04,l1Lm0Jn6xt1C
@UsdPrimvarReader
=varname fallback|out
^j 0ojj	aBGjAo,t00,t04
^d 0odd	aBGjAo,t00,tAn
^o 0ooo	aBGjAo,t00,t00
^h 0ohh	aBGjAo,t00,t00
^i 0oii	aBGjAo,t00,t04
^q 0oqq	aBGjAo,t00,t05
^r 0orr	aBGjAo,t00,t06
^s 0oss	aBGjAo,t00,t07
@UsdTransform2d
=in rotation scale translation|out
~ 0qiqqq	aBGjBS,t05,t04,t1E,t05
@UsdUVTexture
=file st wrapS wrapT fallback scale bias|r g b a rgb rgba
~ 0hqoofffiiiief 2.2	aBGi6qjBh,+t00,+dA9,+gAXtBa,+gAXtBa,+t08,+t1H,+t07
=file st wrapS wrapT fallback scale bias|r g b a rgb
~23 1hqoofffiiiie 2.3*	aBGjBh,t00,dA9,gAXtBa,gAXtBa,t08,t1H,t07
@absorption_vdf
=absorption|out
~ 0rc	aBKf3ujBZ,t0L
@absval
=in|out
^i 0ii	aBMjBS,t0J,eAr
^e 0ee	aBMjBS,t0L,eAr
^f 0ff	aBMjBS,t0M,eAr
^q 0qq	aBMjBS,t0K,eAr
^r 0rr	aBMjBS,t0L,eAr
^s 0ss	aBMjBS,t0M,eAr
@acescg_to_lin_rec709
=in|out
^e 0ee	aBHjAc,t0L
^f 0ff	aBHjAc,t0P
@acos
=in|out
^i 0ii	aBMjBS,t0J,eAr
^q 0qq	aBMjBS,t0K,eAr
^r 0rr	aBMjBS,t0L,eAr
^s 0ss	aBMjBS,t0M,eAr
@add
=in1 in2|out
~bsdf 0aaa	aBKf2IjBZ,f4vt00,f7ut00
~edf 0bbb	aBKf2JjBZ,f4wt00,f7vt00
~vdf 0ccc	aBKf2KjBZ,f4xt00,f7wt00
^i 0iii	aBMjBS,t0J,t0J,eAs
^j 0jjj	aBMjBS,t04,t04,eAs
^e 0eee	aBMjBS,t0L,t0L,eAs
^f 0fff	aBMjBS,t0M,t0M,eAs
^q 0qqq	aBMjBS,t0K,t0K,eAs
^r 0rrr	aBMjBS,t0L,t0L,eAs
^s 0sss	aBMjBS,t0M,t0M,eAs
^m 0mmm	aBMjBS,t1V,t0Y,eAs
^n 0nnn	aBMjBS,t1W,t0Z,eAs
^eFA 0eie	aBMjBS,t0L,t0J,eAs
^fFA 0fif	aBMjBS,t0M,t0J,eAs
^qFA 0qiq	aBMjBS,t0K,t0J,eAs
^rFA 0rir	aBMjBS,t0L,t0J,eAs
^sFA 0sis	aBMjBS,t0M,t0J,eAs
^mFA 0mim	aBMjBS,t1V,t0J,eAs
^nFA 0nin	aBMjBS,t1W,t0J,eAs
@adobergb_to_lin_rec709
=in|out
^e 0ee	aBHjAc,t0L
^f 0ff	aBHjAc,t0P
@and
=in1 in2|out
ND_logical_and 0ddd	aBMjAe,tAn,tAn,eAs
@anisotropic_vdf
=absorption scattering anisotropy|out
~ 0rric	aBKf3vjBZ,t0L,t0L,t0J
@artistic_ior
=reflectivity edge_color|ior extinction
~ 0eeee	aBKf4FjBZ,bBOt19,bBOt1B
@asin
=in|out
^i 0ii	aBMjBS,t0J,eAr
^q 0qq	aBMjBS,t0K,eAr
^r 0rr	aBMjBS,t0L,eAr
^s 0ss	aBMjBS,t0M,eAr
@atan2
=iny inx|out
^i 0iii	aBMjBS,t0J,t1L,eAu
^q 0qqq	aBMjBS,t0K,t1S,eAu
^r 0rrr	aBMjBS,t0L,t1T,eAu
^s 0sss	aBMjBS,t0M,t1U,eAu
@bitangent
=space index|out
^r 0ojr	aBMjAo,gBTtBX,t04,c0Q
@blackbody
=temperature|out
~ 0ie	aBKf7VjBZ,t1y
@blur
=in size filtertype|out
^i 0iioi	aBMjAk,t0J,t0J,gAZtAY,eAr
^e 0eioe	aBMjAk,t0L,t0J,gAZtAY,eAr
^f 0fiof	aBMjAk,t0M,t0J,gAZtAY,eAr
^q 0qioq	aBMjAk,t0K,t0J,gAZtAY,eAr
^r 0rior	aBMjAk,t0L,t0J,gAZtAY,eAr
^s 0sios	aBMjAk,t0M,t0J,gAZtAY,eAr
@bump
=height scale normal tangent bitangent|out
^r 0iirrrr	aBMjAo,f2jn5Fo1Lp0Jt04,f7mn7oo1Lp0Jt1C,d6vf8gn6u,dA6f8hn8m,d36f8an31,f70
@burley_diffuse_bsdf
=weight color roughness normal|out
~ 0ieira	aBKf26jBZ,l1Lm0Jt1L,t0j,t0J,d6v
@burn
=fg bg mix|out
^i 0iiii	aBMjAd,t0J,t0J,t1L,eAW
^e 0eeie	aBMjAd,t0L,t0L,t1L,eAW
^f 0ffif	aBMjAd,t0M,t0M,t1L,eAW
@ceil
=in|out
^i 0ii	aBMjBS,t0J,eAr
^e 0ee	aBMjBS,t0L,eAr
^f 0ff	aBMjBS,t0M,eAr
^q 0qq	aBMjBS,t0K,eAr
^r 0rr	aBMjBS,t0L,eAr
^s 0ss	aBMjBS,t0M,eAr
^j 0ij	aBMjBS,t0J,eAr
@cellnoise2d
=texcoord|out
^i 0qi	aBMjBc,dA9,c0J
@cellnoise3d
=position|out
^i 0ri	aBMjBd,d7G,c0J
@checkerboard
=color1 color2 uvtiling uvoffset texcoord|out
^e 0eeqqqe	aBMjBc,f9Bn3at1T,f9an3bt0L,f9dnA8t22,f9QnA7t05,dA9f9Gn8o
@chiang_hair_absorption_from_color
=color azimuthal_roughness|absorption
~ 0eir	aBKf3AjBZ,t1T,t0m
@chiang_hair_bsdf
=tint_R tint_TT tint_TRT ior roughness_R roughness_TT roughness_TRT cuticle_angle absorption_coefficient normal curve_direction|out
~ 0eeeiqqqirrra	aBKf27jBZ,t1F,t1F,t1F,t1d,t0h,t0f,t0n,t0u,t0L,d6v,dA6
@chiang_hair_roughness
=longitudinal azimuthal scale_TT scale_TRT|roughness_R roughness_TT roughness_TRT
~ 0iiiiqqq	aBKf3CjBZ,t0g,t0m,t0u,t1l
@circle
=texcoord center radius|out
^i 0qqii	aBMjBc,dA9,t05,t0u
@clamp
=in low high|out
^i 0iiii	aBMjBS,t0J,t0J,t1L,eAr
^e 0eeee	aBMjBS,t0L,t0L,t1T,eAr
^f 0ffff	aBMjBS,t0M,t0M,t1U,eAr
^q 0qqqq	aBMjBS,t0K,t0K,t1S,eAr
^r 0rrrr	aBMjBS,t0L,t0L,t1T,eAr
^s 0ssss	aBMjBS,t0M,t0M,t1U,eAr
^eFA 0eiie	aBMjBS,t0L,t0J,t1L,eAr
^fFA 0fiif	aBMjBS,t0M,t0J,t1L,eAr
^qFA 0qiiq	aBMjBS,t0K,t0J,t1L,eAr
^rFA 0riir	aBMjBS,t0L,t0J,t1L,eAr
^sFA 0siis	aBMjBS,t0M,t0J,t1L,eAr
@cloverleaf
=texcoord center radius|out
^i 0qqii	aBMjBc,dA9,t05,t0u
@colorcorrect
=in hue saturation gamma lift gain contrast contrastpivot exposure|out
^e 0eiiiiiiiie	aBMjAT,f9In5dt1F,f7Yn5Ho1Lp0Jt04,f2Zn7io1Lp0Jt1C,f2qn5Co1rp0Jt1C,f7Mn63o1Lp0Jt04,f6jn5Bo1Lp0Jt1C,f6Bn3zo1Lp0Jt1C,f7En40o1Lp0Jt0u,f6nn4po1Lp02t04
^f 0fiiiiiiiif	aBMjAT,f9In5dt1G,f7Yn5Ho1Lp0Jt04,f2Zn7io1Lp0Jt1C,f2qn5Co1rp0Jt1C,f7Mn63o1Lp0Jt04,f6jn5Bo1Lp0Jt1C,f6Bn3zo1Lp0Jt1C,f7En40o1Lp0Jt0u,f6nn4po1Lp02t04
@combine2
=in1 in2|out
^q 0iiq	aBMjAa,t0J,t0J,c0K
^fCF 0eif	aBMjAa,t0L,t0J,c0M
^sVF 0ris	aBMjAa,t0L,t0J,c0M
^sVV 0qqs	aBMjAa,t0K,t0K,c0M
@combine3
=in1 in2 in3|out
^e 0iiie	aBMjAa,t0J,t0J,t0J,c0L
^r 0iiir	aBMjAa,t0J,t0J,t0J,c0L
@combine4
=in1 in2 in3 in4|out
^f 0iiiif	aBMjAa,t0J,t0J,t0J,t0J,c0M
^s 0iiiis	aBMjAa,t0J,t0J,t0J,t0J,c0M
@conductor_bsdf
=weight ior extinction roughness retroreflective thinfilm_thickness thinfilm_ior normal tangent distribution|out
~ 0ieeqdiirroa	aBKf2OjBZ,l1Lm0Jt1L,t0l,t1t,t0f,tAn,rBUsAmt04,t1b,d6v,dA6,gAptAp
@conical_edf
=color normal inner_angle outer_angle|out
~ 0eriib	aBKf3xjBZ,t1T,d6v,t20,t0J
@constant
=value|out
^i 0ii	aBMjBb,t0J,c0J
^e 0ee	aBMjBb,t0L,c0L
^f 0ff	aBMjBb,t0M,c0M
^q 0qq	aBMjBb,t0K,c0K
^r 0rr	aBMjBb,t0L,c0L
^s 0ss	aBMjBb,t0M,c0M
^d 0dd	aBMjBb,tAn,cAn
^j 0jj	aBMjBb,t04,c04
^m 0mm	aBMjBb,t1V,c1V
^n 0nn	aBMjBb,t1W,c1W
^o 0oo	aBMjBb,t00,c00
^h 0hh	aBMjBb,t00,c00
@contrast
=in amount pivot|out
^i 0iiii	aBMjAT,t0J,t1L,t0u,eAr
^e 0eeee	aBMjAT,t0L,t1T,t0w,eAr
^f 0ffff	aBMjAT,t0M,t1U,t0x,eAr
^q 0qqqq	aBMjAT,t0K,t1S,t0v,eAr
^r 0rrrr	aBMjAT,t0L,t1T,t0w,eAr
^s 0ssss	aBMjAT,t0M,t1U,t0x,eAr
^eFA 0eiie	aBMjAT,t0L,t1L,t0u,eAr
^fFA 0fiif	aBMjAT,t0M,t1L,t0u,eAr
^qFA 0qiiq	aBMjAT,t0K,t1L,t0u,eAr
^rFA 0riir	aBMjAT,t0L,t1L,t0u,eAr
^sFA 0siis	aBMjAT,t0M,t1L,t0u,eAr
@convert
=in|out
^i_color3 0ie	aBMjAa,t0J,c0L
^i_color4 0if	aBMjAa,t0J,c0M
^i_vector2 0iq	aBMjAa,t0J,c0K
^i_vector3 0ir	aBMjAa,t0J,c0L
^i_vector4 0is	aBMjAa,t0J,c0M
^e_color4 0ef	aBMjAa,t0L,c0M
^e_vector2 0eq	aBMjAa,t0L,c0K
^e_vector3 0er	aBMjAa,t0L,c0L
^e_vector4 0es	aBMjAa,t0L,c0M
^f_color3 0fe	aBMjAa,t0M,c0L
^f_vector2 0fq	aBMjAa,t0M,c0K
^f_vector3 0fr	aBMjAa,t0M,c0L
^f_vector4 0fs	aBMjAa,t0M,c0M
^q_color3 0qe	aBMjAa,t0K,c0L
^q_color4 0qf	aBMjAa,t0K,c0M
^q_vector3 0qr	aBMjAa,t0K,c0L
^q_vector4 0qs	aBMjAa,t0K,c0M
^r_color3 0re	aBMjAa,t0L,c0L
^r_color4 0rf	aBMjAa,t0L,c0M
^r_vector2 0rq	aBMjAa,t0L,c0K
^r_vector4 0rs	aBMjAa,t0L,c0M
^s_color3 0se	aBMjAa,t0M,c0L
^s_color4 0sf	aBMjAa,t0M,c0M
^s_vector2 0sq	aBMjAa,t0M,c0K
^s_vector3 0sr	aBMjAa,t0M,c0L
^d_float 0di	aBMjAa,tAn,c0J
^d_color3 0de	aBMjAa,tAn,c0L
^d_color4 0df	aBMjAa,tAn,c0M
^d_vector2 0dq	aBMjAa,tAn,c0K
^d_vector3 0dr	aBMjAa,tAn,c0L
^d_vector4 0ds	aBMjAa,tAn,c0M
^d_integer 0dj	aBMjAa,tAn,c04
^j_float 0ji	aBMjAa,t04,c0J
^j_color3 0je	aBMjAa,t04,c0L
^j_color4 0jf	aBMjAa,t04,c0M
^j_vector2 0jq	aBMjAa,t04,c0K
^j_vector3 0jr	aBMjAa,t04,c0L
^j_vector4 0js	aBMjAa,t04,c0M
^j_boolean 0jd	aBMjAa,t04,cAn
^e_surfaceshader 0ep 1.0*	aBMf49jBe,t06
^f_surfaceshader 0fp 1.0*	aBMf4AjBe,t07
^i_surfaceshader 0ip 1.0*	aBMf4BjBe,t04
^q_surfaceshader 0qp 1.0*	aBMf4DjBe,t05
^r_surfaceshader 0rp 1.0*	aBMf4DjBe,t06
^s_surfaceshader 0sp 1.0*	aBMf4EjBe,t07
^j_surfaceshader 0jp 1.0*	aBMf4CjBe,t04
^d_surfaceshader 0dp 1.0*	aBMf48jBe,tAn
@cos
=in|out
^i 0ii	aBMjBS,t0J,eAr
^q 0qq	aBMjBS,t0K,eAr
^r 0rr	aBMjBS,t0L,eAr
^s 0ss	aBMjBS,t0M,eAr
@creatematrix
=in1 in2 in3|out
^r_matrix33 0rrrm	aBMjBS,t1M,t0T,t0Q,c1N
=in1 in2 in3 in4|out
^r_matrix44 1rrrrn	aBMjBS,t1M,t0T,t0Q,t0L,c1P
^s_matrix44 1ssssn	aBMjBS,t1O,t0U,t0R,t0P,c1P
@crosshatch
=texcoord uvtiling uvoffset thickness staggered|out
^e 0qqqide	aBMjBc,dA9,t1S,t0K,t0e,tAn
@crossproduct
=in1 in2|out
^r 0rrr	aBMjBS,t0L,t0L,eAs
@deon_hair_absorption_from_melanin
=melanin_concentration melanin_redness eumelanin_color pheomelanin_color|absorption
~ 0iieer	aBKf3BjBZ,t0o,t0u,bBOfAgt11,bBOfAgt18
@determinant
=in|out
^m 0mi	aBMjBS,t1V,c1L
^n 0ni	aBMjBS,t1W,c1L
@dielectric_bsdf
=weight tint ior roughness retroreflective thinfilm_thickness thinfilm_ior normal tangent distribution scatter_mode|out
~ 0ieiqdiirrooa	aBKf2PjBZ,l1Lm0Jt1L,t1T,t1b,t0f,tAn,rBUsAmt04,t1b,d6v,dA6,gAptAp,g7Jt7I
@difference
=fg bg mix|out
^i 0iiii	aBMjAd,t0J,t0J,t1L,eAW
^e 0eeie	aBMjAd,t0L,t0L,t1L,eAW
^f 0ffif	aBMjAd,t0M,t0M,t1L,eAW
@directional_light
=direction color intensity|out
~ 0reik	aBIf2EjBN,f68,f65,f67
@disjointover
=fg bg mix|out
^f 0ffif	aBMjAd,t0M,t0M,t1L,eAW
@disney_principled
=baseColor metallic roughness anisotropic specular specularTint sheen sheenTint clearcoat clearcoatGloss specTrans ior subsurface subsurfaceDistance|out
~ 0eiiiiiiiiiiiiep	aAvf8qjBZ,k2vn2wt0i,k2vl1Lm0Jn6St0J,k2vl1Lm0Jn7bt0u,k8Hl1Lm0Jn2lt0J,k8Hl1Lm0Jn8Ht0u,k8Hl1Lm0Jn8Pt04,k83l1Lm0Jn83t0J,k83l1Lm0Jn86t0u,k3Hl1Lm0Jn3Ht0J,k3Hl1Lm0Jn3It1L,k9ul1Lm0Jn8Bt0J,k9un5Ko1rp1Lt1b,k8Sn8St0J,k8Sn8Vt1T
@displacement
=displacement scale|out
^i 0iig	aBKf2AjBZ,f7lt0J,f7pt1L
^r 0rig	aBKf2AjBZ,fAEt0L,f7pt1L
@distance
=in1 in2|out
^q 0qqi	aBMjBS,nAst0K,nAtt0K
^r 0rri	aBMjBS,nAst0L,nAtt0L
^s 0ssi	aBMjBS,nAst0M,nAtt0M
@divide
=in1 in2|out
^i 0iii	aBMjBS,t0J,t1L,eAs
^e 0eee	aBMjBS,t0L,t1T,eAs
^f 0fff	aBMjBS,t0M,t1U,eAs
^q 0qqq	aBMjBS,t0K,t1S,eAs
^r 0rrr	aBMjBS,t0L,t1T,eAs
^s 0sss	aBMjBS,t0M,t1U,eAs
^m 0mmm	aBMjBS,t1V,t1V,eAs
^n 0nnn	aBMjBS,t1W,t1W,eAs
^eFA 0eie	aBMjBS,t0L,t1L,eAs
^fFA 0fif	aBMjBS,t0M,t1L,eAs
^qFA 0qiq	aBMjBS,t0K,t1L,eAs
^rFA 0rir	aBMjBS,t0L,t1L,eAs
^sFA 0sis	aBMjBS,t0M,t1L,eAs
@dodge
=fg bg mix|out
^i 0iiii	aBMjAd,t0J,t0J,t1L,eAW
^e 0eeie	aBMjAd,t0L,t0L,t1L,eAW
^f 0ffif	aBMjAd,t0M,t0M,t1L,eAW
@dot
=in note|out
^i 0ioi	aBMjBY,t0J,t00,eAr
^e 0eoe	aBMjBY,t0L,t00,eAr
^f 0fof	aBMjBY,t0M,t00,eAr
^q 0qoq	aBMjBY,t0K,t00,eAr
^r 0ror	aBMjBY,t0L,t00,eAr
^s 0sos	aBMjBY,t0M,t00,eAr
^d 0dod	aBMjBY,tAn,t00,eAr
^j 0joj	aBMjBY,t04,t00,eAr
^m 0mom	aBMjBY,t1V,t00,eAr
^n 0non	aBMjBY,t1W,t00,eAr
^o 0ooo	aBMjBY,t00,t00,eAr
^h 0hoh	aBMjBY,t00,t00,eAr
^p 0pop	aBMjBY,t00,t00,eAr
^g 0gog	aBMjBY,t00,t00,eAr
^t 0tot	aBMjBY,t00,t00,eAr
^k 0kok	aBMjBY,t00,t00,eAr
@dotproduct
=in1 in2|out
^q 0qqi	aBMjBS,t0K,t0K,c0J
^r 0rri	aBMjBS,t0L,t0L,c0J
^s 0ssi	aBMjBS,t0M,t0M,c0J
@exp
=in|out
^i 0ii	aBMjBS,t0J,eAr
^q 0qq	aBMjBS,t0K,eAr
^r 0rr	aBMjBS,t0L,eAr
^s 0ss	aBMjBS,t0M,eAr
@extract
=in index|out
^e 0eji	aBMjAa,t0L,l1km04t04,c0J
^f 0fji	aBMjAa,t0M,l1qm04t04,c0J
^q 0qji	aBMjAa,t0K,l1Cm04t04,c0J
^r 0rji	aBMjAa,t0L,l1km04t04,c0J
^s 0sji	aBMjAa,t0M,l1qm04t04,c0J
^m 0mjr	aBMjAa,t0N,l1km04t04,c0L
^n 0njs	aBMjAa,t0O,l1qm04t04,c0M
@facingratio
=viewdirection normal faceforward invert|out
^i 0rrddi	aBJjBW,dAI,d6v,tBl,tAn,c0J
@flake2d
=size roughness coverage texcoord normal tangent bitangent|id rand presence flakenormal
~ 0iiiqrrrjiir	aBMjBc,f8At0b,f7et0g,f4Pt0u,dA9f9G,d6vf8g,dA6f8h,d36f8a,c04fAA,c0Jf7N,c0Jf4Q,c6vf95
@flake3d
=size roughness coverage position normal tangent bitangent|id rand presence flakenormal
~ 0iiirrrrjiir	aBMjBd,f8At0b,f7et0g,f4Pt0u,d7Gf9H,d6vf8g,dA6f8h,d36f8a,c04fAA,c0Jf7N,c0Jf4Q,c6vf95
@floor
=in|out
^i 0ii	aBMjBS,t0J,eAr
^e 0ee	aBMjBS,t0L,eAr
^f 0ff	aBMjBS,t0M,eAr
^q 0qq	aBMjBS,t0K,eAr
^r 0rr	aBMjBS,t0L,eAr
^s 0ss	aBMjBS,t0M,eAr
^j 0ij	aBMjBS,t0J,eAr
@fract
=in|out
^i 0ii	aBMjBS,t0J,eAr
^e 0ee	aBMjBS,t0L,eAr
^f 0ff	aBMjBS,t0M,eAr
^q 0qq	aBMjBS,t0K,eAr
^r 0rr	aBMjBS,t0L,eAr
^s 0ss	aBMjBS,t0M,eAr
@fractal2d
=amplitude octaves lacunarity diminish texcoord|out
^i 0ijiiqi	aBMjBc,t1L,t1q,t1l,t0u,dA9,c0J
^e 0rjiiqe	aBMjBc,t1T,t1q,t1l,t0u,dA9,c0L
^f 0sjiiqf	aBMjBc,t1U,t1q,t1l,t0u,dA9,c0M
^q 0qjiiqq	aBMjBc,t1S,t1q,t1l,t0u,dA9,c0K
^r 0rjiiqr	aBMjBc,t1T,t1q,t1l,t0u,dA9,c0L
^s 0sjiiqs	aBMjBc,t1U,t1q,t1l,t0u,dA9,c0M
^eFA 0ijiiqe	aBMjBc,t1L,t1q,t1l,t0u,dA9,c0L
^fFA 0ijiiqf	aBMjBc,t1L,t1q,t1l,t0u,dA9,c0M
^qFA 0ijiiqq	aBMjBc,t1L,t1q,t1l,t0u,dA9,c0K
^rFA 0ijiiqr	aBMjBc,t1L,t1q,t1l,t0u,dA9,c0L
^sFA 0ijiiqs	aBMjBc,t1L,t1q,t1l,t0u,dA9,c0M
@fractal3d
=amplitude octaves lacunarity diminish position|out
^i 0ijiiri	aBMjBd,t1L,t1q,t1l,t0u,d7G,c0J
^e 0rjiire	aBMjBd,t1T,t1q,t1l,t0u,d7G,c0L
^f 0sjiirf	aBMjBd,t1U,t1q,t1l,t0u,d7G,c0M
^q 0qjiirq	aBMjBd,t1S,t1q,t1l,t0u,d7G,c0K
^r 0rjiirr	aBMjBd,t1T,t1q,t1l,t0u,d7G,c0L
^s 0sjiirs	aBMjBd,t1U,t1q,t1l,t0u,d7G,c0M
^eFA 0ijiire	aBMjBd,t1L,t1q,t1l,t0u,d7G,c0L
^fFA 0ijiirf	aBMjBd,t1L,t1q,t1l,t0u,d7G,c0M
^qFA 0ijiirq	aBMjBd,t1L,t1q,t1l,t0u,d7G,c0K
^rFA 0ijiirr	aBMjBd,t1L,t1q,t1l,t0u,d7G,c0L
^sFA 0ijiirs	aBMjBd,t1L,t1q,t1l,t0u,d7G,c0M
@frame
=|out
^i 0i	aBMjAV,c1L
@g18_rec709_to_lin_rec709
=in|out
^e 0ee	aBHjAc,t0L
^f 0ff	aBHjAc,t0P
@g22_ap1_to_lin_rec709
=in|out
^e 0ee	aBHjAc,t0L
^f 0ff	aBHjAc,t0P
@g22_rec709_to_lin_rec709
=in|out
^e 0ee	aBHjAc,t0L
^f 0ff	aBHjAc,t0P
@generalized_schlick_bsdf
=weight color0 color82 color90 exponent roughness retroreflective thinfilm_thickness thinfilm_ior normal tangent distribution scatter_mode|out
~ 0ieeeiqdiirrooa	aBKf2QjBZ,l1Lm0Jt1L,t1T,t1T,t1T,t1x,t0f,tAn,rBUsAmt04,t1b,d6v,dA6,gAptAp,g7Jt7I
@generalized_schlick_edf
=color0 color90 exponent base|out
~ 0eeibb	aBKf6gjBZ,t1T,t1T,t1x,t00
@geomcolor
=index|out
^i 0ji	aBMjAo,t04,c0J
^e 0je	aBMjAo,t04,c0L
^f 0jf	aBMjAo,t04,c0M
@geompropvalue
=geomprop default|out
^j 0ojj	aBMjAo,t00,t04,c04
^d 0odd	aBMjAo,t00,tAn,cAn
^i 0oii	aBMjAo,t00,t0J,c0J
^e 0oee	aBMjAo,t00,t0L,c0L
^f 0off	aBMjAo,t00,t0M,c0M
^q 0oqq	aBMjAo,t00,t0K,c0K
^r 0orr	aBMjAo,t00,t0L,c0L
^s 0oss	aBMjAo,t00,t0M,c0M
@geompropvalueuniform
=geomprop default|out
^o 0ooo	aBMjAo,t00,t00,c00
^h 0ohh	aBMjAo,t00,t00,c00
@glossiness_anisotropy
=glossiness anisotropy|out
~ 0iiq	aBKf38jBZ,l1Lm0Jt1L,l1Lm0Jt0J
@gltf_anisotropy_image
=file default texcoord pivot scale rotate offset operationorder uaddressmode vaddressmode filtertype anisotropy_strength anisotropy_rotation|anisotropy_strength_out anisotropy_rotation_out
~ 0hrqqqiqjoooiiii 1.0*	aAwjBh,k5Ot00,k5Ot1R,dA9k5O,k5Ot0A,k5Ot1E,k5Ol1um04rAlsAUt04,k5Ot05,k5Ot04,gAhk5OtBa,gAhk5OtBa,gAbk5OtBP,k2ml1Cm04n2ot1C,k2ml1zm04n2nt04,t04,t04
@gltf_colorimage
=file default texcoord pivot scale rotate offset operationorder uaddressmode vaddressmode filtertype color geomcolor|outcolor outa
~ 0hfqqqiqjoooffei 1.0*	aAwjBh,k5Ot00,k5Ot07,dA9k5O,k5Ot0A,k5Ot1E,k5Ol1um04rAlsAUt04,k5Ot05,k5Ot1C,gAhk5OtBa,gAhk5OtBa,gAbk5OtBP,k3Yt1H,k3Yn5Et1H,t06,t04
@gltf_image
=file factor default texcoord pivot scale rotate offset operationorder uaddressmode vaddressmode filtertype|out
^e_color3_1_0 0heeqqqiqjoooe 1.0*	aAwjBh,t00,t1J,t06,dA9,t0A,t1E,l1um04rAlsAUt04,t05,t04,gAhtBa,gAhtBa,gAbtBP,t06
^f_color4_1_0 0hffqqqiqjooof 1.0*	aAwjBh,t00,t1K,t07,dA9,t0A,t1E,l1um04rAlsAUt04,t05,t1C,gAhtBa,gAhtBa,gAbtBP,t07
^i_float_1_0 0hiiqqqiqjoooi 1.0*	aAwjBh,t00,t1C,t04,dA9,t0A,t1E,l1um04rAlsAUt04,t05,t04,gAhtBa,gAhtBa,gAbtBP,t04
=file default texcoord pivot scale rotate offset operationorder uaddressmode vaddressmode filtertype|out
^r_vector3_1_0 1hrqqqiqjooor 1.0*	aAwjBh,t00,t06,dA9,t0A,t1E,l1um04rAlsAUt04,t05,t04,gAhtBa,gAhtBa,gAbtBP,t06
@gltf_iridescence_thickness
=file default texcoord pivot scale rotate offset uaddressmode vaddressmode filtertype thicknessMin thicknessMax|out
^i_1_0 0hrqqqiqoooiii 1.0*	aAwjBh,k5Ot00,k5Ot06,dA9k5O,k5Ot05,k5Ot1E,k5Ot04,k5Ot05,gAhk5OtBa,gAhk5OtBa,gAbk5OtBP,k9gt1h,k9gt1v,t04
@gltf_normalmap
=file default texcoord pivot scale rotate offset operationorder uaddressmode vaddressmode filtertype|out
^r_1_0 0hrqqqiqjooor 1.0*	aAwjBh,t00,t0y,dA9,t0A,t1E,l1um04rAlsAUt04,t05,t04,gAhtBa,gAhtBa,gAbtBP,t06
@gltf_pbr
=base_color metallic roughness normal tangent occlusion transmission specular specular_color ior alpha alpha_mode alpha_cutoff iridescence iridescence_ior iridescence_thickness sheen_color sheen_roughness clearcoat clearcoat_roughness clearcoat_normal emissive emissive_strength thickness attenuation_distance attenuation_color anisotropy_strength anisotropy_rotation dispersion|out
^p 0eiirriiieiijiiiieiiireiiieiiip 2.0.1*	aAwfAqjBZ,k2vl1Fm06n2wt1F,k2vl1Cm04n6St1C,k2vl1Cm04n7bt1C,d6vk2vn6u,dA6k2vn8m,k2vl1Cm04n6xt1C,k2vl1Cm04n9ut04,k2vl1Cm04n8Ht1C,k2vm06n8Jo1Ft1F,k2vm1Cn5Qo1qt1b,k2el1Cm04n2et1C,g6wh0Bk2en2gt04,k2el1Cm04n2ft0u,k5ml1Cm04n5mt04,k5mm1Cn5no1qt1Z,k5mm04n5oo1vp1ht1h,k83l1Fm06n84t06,k83l1Cm04n85t04,k3Hl1Cm04n3Ht04,k3Hl1Cm04n3Kt04,d6vk3Hn3J,k4hl1Fm06n4lt06,k4hm04n4nt1C,kAGm04n9gt04,kAGm04n2t,kAGl1Fm06n2st1F,k2ml1Cm04n2ot04,k2ml1zm04n2nt04,k4Ym04n4Yo1Lt04
@gooch_shade
=warm_color cool_color specular_intensity shininess light_direction|out
~ 0eeiire	aBJf3ojBW,fAKnAJt15,f4Hn4Gt0t,f8Ll1Cm04n8Lt1C,f8Mm1Cn89o1pt21,f6Al1Fm01n64t1D
@grid
=texcoord uvtiling uvoffset thickness staggered|out
^e 0qqqide	aBMjBc,dA9,t1S,t0K,t0e,tAn
@heighttonormal
=in scale texcoord|out
^r 0iiqr	aBMjAk,t0J,m0Jo1xt1L,dA9,c0z
@hexagon
=texcoord center radius|out
^i 0qqii	aBMjBc,dA9,t05,t0u
@hextiledimage
=file default texcoord tiling rotation rotationrange scale scalerange offset offsetrange falloff falloffcontrast lumacoeffs|out
^e 0heqqiqiqiqiiee	aBMjBh,t00,t0L,dA9,t1S,t1L,t0W,t1L,t10,t1L,t0S,t0u,t0u,gASh0rt0q,c0L
^f 0hfqqiqiqiqiief	aBMjBh,t00,t0M,dA9,t1S,t1L,t0W,t1L,t10,t1L,t0S,t0u,t0u,gASh0rt0q,c0M
@hextilednormalmap
=file default texcoord tiling rotation rotationrange scale scalerange offset offsetrange falloff strength flip_g normal tangent bitangent|out
^r 0hrqqiqiqiqiidrrrr	aBMjBS,t00,t0z,dA9,t1S,t1L,t0W,t1L,t10,t1L,t0S,t0u,t1L,tAn,d6v,dA6,d36,c0z
@hsvadjust
=in amount|out
^e 0ere	aBMjAT,t0L,t0V,eAr
^f 0frf	aBMjAT,t0M,t0V,eAr
@hsvtorgb
=in|out
^e 0ee	aBMjAT,t0L,eAr
^f 0ff	aBMjAT,t0M,eAr
@ifequal
=value1 value2 in1 in2|out
^i 0iiiii	aBMjAe,t0J,t0J,t0J,t0J,eAs
^j 0iijjj	aBMjAe,t0J,t0J,t04,t04,eAs
^e 0iieee	aBMjAe,t0J,t0J,t0L,t0L,eAs
^f 0iifff	aBMjAe,t0J,t0J,t0M,t0M,eAs
^q 0iiqqq	aBMjAe,t0J,t0J,t0K,t0K,eAs
^r 0iirrr	aBMjAe,t0J,t0J,t0L,t0L,eAs
^s 0iisss	aBMjAe,t0J,t0J,t0M,t0M,eAs
^m 0iimmm	aBMjAe,t0J,t0J,t0N,t0N,eAs
^n 0iinnn	aBMjAe,t0J,t0J,t0O,t0O,eAs
=value1 value2|out
^d 1iid	aBMjAe,t1L,t0J,cAn
^iI 0jjiii	aBMjAe,t04,t04,t0J,t0J,eAs
^jI 0jjjjj	aBMjAe,t04,t04,t04,t04,eAs
^eI 0jjeee	aBMjAe,t04,t04,t0L,t0L,eAs
^fI 0jjfff	aBMjAe,t04,t04,t0M,t0M,eAs
^qI 0jjqqq	aBMjAe,t04,t04,t0K,t0K,eAs
^rI 0jjrrr	aBMjAe,t04,t04,t0L,t0L,eAs
^sI 0jjsss	aBMjAe,t04,t04,t0M,t0M,eAs
^mI 0jjmmm	aBMjAe,t04,t04,t0N,t0N,eAs
^nI 0jjnnn	aBMjAe,t04,t04,t0O,t0O,eAs
^dI 1jjd	aBMjAe,t1C,t04,cAn
^iB 0ddiii	aBMjAe,tAn,tAn,t0J,t0J,eAs
^jB 0ddjjj	aBMjAe,tAn,tAn,t04,t04,eAs
^eB 0ddeee	aBMjAe,tAn,tAn,t0L,t0L,eAs
^fB 0ddfff	aBMjAe,tAn,tAn,t0M,t0M,eAs
^qB 0ddqqq	aBMjAe,tAn,tAn,t0K,t0K,eAs
^rB 0ddrrr	aBMjAe,tAn,tAn,t0L,t0L,eAs
^sB 0ddsss	aBMjAe,tAn,tAn,t0M,t0M,eAs
^mB 0ddmmm	aBMjAe,tAn,tAn,t0N,t0N,eAs
^nB 0ddnnn	aBMjAe,tAn,tAn,t0O,t0O,eAs
^dB 1ddd	aBMjAe,tAn,tAn,cAn
@ifgreater
=value1 value2 in1 in2|out
^i 0iiiii	aBMjAe,t1L,t0J,t0J,t0J,eAs
^j 0iijjj	aBMjAe,t1L,t0J,t04,t04,eAs
^e 0iieee	aBMjAe,t1L,t0J,t0L,t0L,eAs
^f 0iifff	aBMjAe,t1L,t0J,t0M,t0M,eAs
^q 0iiqqq	aBMjAe,t1L,t0J,t0K,t0K,eAs
^r 0iirrr	aBMjAe,t1L,t0J,t0L,t0L,eAs
^s 0iisss	aBMjAe,t1L,t0J,t0M,t0M,eAs
^m 0iimmm	aBMjAe,t1L,t0J,t0N,t0N,eAs
^n 0iinnn	aBMjAe,t1L,t0J,t0O,t0O,eAs
=value1 value2|out
^d 1iid	aBMjAe,t1L,t0J,cAn
^iI 0jjiii	aBMjAe,t1C,t04,t0J,t0J,eAs
^jI 0jjjjj	aBMjAe,t1C,t04,t04,t04,eAs
^eI 0jjeee	aBMjAe,t1C,t04,t0L,t0L,eAs
^fI 0jjfff	aBMjAe,t1C,t04,t0M,t0M,eAs
^qI 0jjqqq	aBMjAe,t1C,t04,t0K,t0K,eAs
^rI 0jjrrr	aBMjAe,t1C,t04,t0L,t0L,eAs
^sI 0jjsss	aBMjAe,t1C,t04,t0M,t0M,eAs
^mI 0jjmmm	aBMjAe,t1C,t04,t0N,t0N,eAs
^nI 0jjnnn	aBMjAe,t1C,t04,t0O,t0O,eAs
^dI 1jjd	aBMjAe,t1C,t04,cAn
@ifgreatereq
=value1 value2 in1 in2|out
^i 0iiiii	aBMjAe,t1L,t0J,t0J,t0J,eAs
^j 0iijjj	aBMjAe,t1L,t0J,t04,t04,eAs
^e 0iieee	aBMjAe,t1L,t0J,t0L,t0L,eAs
^f 0iifff	aBMjAe,t1L,t0J,t0M,t0M,eAs
^q 0iiqqq	aBMjAe,t1L,t0J,t0K,t0K,eAs
^r 0iirrr	aBMjAe,t1L,t0J,t0L,t0L,eAs
^s 0iisss	aBMjAe,t1L,t0J,t0M,t0M,eAs
^m 0iimmm	aBMjAe,t1L,t0J,t0N,t0N,eAs
^n 0iinnn	aBMjAe,t1L,t0J,t0O,t0O,eAs
=value1 value2|out
^d 1iid	aBMjAe,t1L,t0J,cAn
^iI 0jjiii	aBMjAe,t1C,t04,t0J,t0J,eAs
^jI 0jjjjj	aBMjAe,t1C,t04,t04,t04,eAs
^eI 0jjeee	aBMjAe,t1C,t04,t0L,t0L,eAs
^fI 0jjfff	aBMjAe,t1C,t04,t0M,t0M,eAs
^qI 0jjqqq	aBMjAe,t1C,t04,t0K,t0K,eAs
^rI 0jjrrr	aBMjAe,t1C,t04,t0L,t0L,eAs
^sI 0jjsss	aBMjAe,t1C,t04,t0M,t0M,eAs
^mI 0jjmmm	aBMjAe,t1C,t04,t0N,t0N,eAs
^nI 0jjnnn	aBMjAe,t1C,t04,t0O,t0O,eAs
^dI 1jjd	aBMjAe,t1C,t04,cAn
@image
=file layer default texcoord uaddressmode vaddressmode filtertype framerange frameoffset frameendaction|out
^i 0hoiqoooojoi	aBMjBh,n4tt00,n5yt00,n4Kt0J,dA9n8o,gAhn2WtBa,gAhn2XtBa,gAbn4utBP,n54t00,n53t04,gAhn52tAf,c0J
^e 0hoeqoooojoe	aBMjBh,n4tt00,n5yt00,n4Kt0L,dA9n8o,gAhn2WtBa,gAhn2XtBa,gAbn4utBP,n54t00,n53t04,gAhn52tAf,c0L
^f 0hofqoooojof	aBMjBh,n4tt00,n5yt00,n4Kt0M,dA9n8o,gAhn2WtBa,gAhn2XtBa,gAbn4utBP,n54t00,n53t04,gAhn52tAf,c0M
^q 0hoqqoooojoq	aBMjBh,n4tt00,n5yt00,n4Kt0K,dA9n8o,gAhn2WtBa,gAhn2XtBa,gAbn4utBP,n54t00,n53t04,gAhn52tAf,c0K
^r 0horqoooojor	aBMjBh,n4tt00,n5yt00,n4Kt0L,dA9n8o,gAhn2WtBa,gAhn2XtBa,gAbn4utBP,n54t00,n53t04,gAhn52tAf,c0L
^s 0hosqoooojos	aBMjBh,n4tt00,n5yt00,n4Kt0M,dA9n8o,gAhn2WtBa,gAhn2XtBa,gAbn4utBP,n54t00,n53t04,gAhn52tAf,c0M
@in
=fg bg mix|out
^f 0ffif	aBMjAd,t0M,t0M,t1L,eAW
@inside
=in mask|out
^i 0iii	aBMjAd,t0J,t1L,eAr
^e 0eie	aBMjAd,t0L,t1L,eAr
^f 0fif	aBMjAd,t0M,t1L,eAr
@invert
=in amount|out
^i 0iii	aBMjBS,t0J,t1L,eAr
^e 0eee	aBMjBS,t0L,t1T,eAr
^f 0fff	aBMjBS,t0M,t1U,eAr
^q 0qqq	aBMjBS,t0K,t1S,eAr
^r 0rrr	aBMjBS,t0L,t1T,eAr
^s 0sss	aBMjBS,t0M,t1U,eAr
^eFA 0eie	aBMjBS,t0L,t1L,eAr
^fFA 0fif	aBMjBS,t0M,t1L,eAr
^qFA 0qiq	aBMjBS,t0K,t1L,eAr
^rFA 0rir	aBMjBS,t0L,t1L,eAr
^sFA 0sis	aBMjBS,t0M,t1L,eAr
@invertmatrix
=in|out
^m 0mm	aBMjBS,t1V,eAr
^n 0nn	aBMjBS,t1W,eAr
@latlongimage
=file default viewdir rotation|out
~ 0herie	aBMjBh,n4tt00,n4Kt0L,nAFt0Q,l1um04n6DrAlsAUt0J,c0L
@layer
=top base|out
~bsdf 0aaa	aBKf60jBZ,t00,t00
~vdf 0aca	aBKf5zjBZ,t00,t00
@light
=edf intensity exposure|out
~ 0biik	aBKf2BjBZ,f4dt00,f6it1L,f4qt0J
@lin_adobergb_to_lin_rec709
=in|out
^e 0ee	aBHjAc,t0L
^f 0ff	aBHjAc,t0P
@lin_displayp3_to_lin_rec709
=in|out
^e 0ee	aBHjAc,t0L
^f 0ff	aBHjAc,t0P
@line
=texcoord center radius point1 point2|out
^i 0qqiqqi	aBMjBc,dA9,t05,t0g,t0p,t13
@ln
=in|out
^i 0ii	aBMjBS,t1L,eAr
^q 0qq	aBMjBS,t1S,eAr
^r 0rr	aBMjBS,t1T,eAr
^s 0ss	aBMjBS,t1U,eAr
@luminance
=in lumacoeffs|out
^e 0eee	aBMjAT,t0L,gASh0rt0q,eAr
^f 0fef	aBMjAT,t0M,gASh0rt0q,eAr
@magnitude
=in|out
^q 0qi	aBMjBS,t0K,c0J
^r 0ri	aBMjBS,t0L,c0J
^s 0si	aBMjBS,t0M,c0J
@mask
=fg bg mix|out
^f 0ffif	aBMjAd,t0M,t0M,t1L,eAW
@matte
=fg bg mix|out
^f 0ffif	aBMjAd,t0M,t0M,t1L,eAW
@max
=in1 in2|out
^i 0iii	aBMjBS,t0J,t0J,eAs
^e 0eee	aBMjBS,t0L,t0L,eAs
^f 0fff	aBMjBS,t0M,t0M,eAs
^q 0qqq	aBMjBS,t0K,t0K,eAs
^r 0rrr	aBMjBS,t0L,t0L,eAs
^s 0sss	aBMjBS,t0M,t0M,eAs
^eFA 0eie	aBMjBS,t0L,t0J,eAs
^fFA 0fif	aBMjBS,t0M,t0J,eAs
^qFA 0qiq	aBMjBS,t0K,t0J,eAs
^rFA 0rir	aBMjBS,t0L,t0J,eAs
^sFA 0sis	aBMjBS,t0M,t0J,eAs
@measured_edf
=color normal file|out
~ 0erhb	aBKf3wjBZ,t1T,d6v,t00
@min
=in1 in2|out
^i 0iii	aBMjBS,t0J,t0J,eAs
^e 0eee	aBMjBS,t0L,t0L,eAs
^f 0fff	aBMjBS,t0M,t0M,eAs
^q 0qqq	aBMjBS,t0K,t0K,eAs
^r 0rrr	aBMjBS,t0L,t0L,eAs
^s 0sss	aBMjBS,t0M,t0M,eAs
^eFA 0eie	aBMjBS,t0L,t0J,eAs
^fFA 0fif	aBMjBS,t0M,t0J,eAs
^qFA 0qiq	aBMjBS,t0K,t0J,eAs
^rFA 0rir	aBMjBS,t0L,t0J,eAs
^sFA 0sis	aBMjBS,t0M,t0J,eAs
@minus
=fg bg mix|out
^i 0iiii	aBMjAd,t0J,t0J,t1L,eAW
^e 0eeie	aBMjAd,t0L,t0L,t1L,eAW
^f 0ffif	aBMjAd,t0M,t0M,t1L,eAW
@mix
=fg bg mix|out
~bsdf 0aaia	aBKf6ZjBZ,t00,t00,f6cl1Lm0Jt0J
~edf 0bbib	aBKf6ajBZ,t00,t00,f6cl1Lm0Jt0J
~vdf 0ccic	aBKf6bjBZ,t00,t00,f6cl1Lm0Jt0J
^i 0iiii	aBMjAd,t0J,t0J,o1Lp0Jt0J,eAW
^e 0eeie	aBMjAd,t0L,t0L,o1Lp0Jt0J,eAW
^e_color3 0eeee	aBMjAd,t0L,t0L,o1Jp0Dt0L,eAW
^f 0ffif	aBMjAd,t0M,t0M,o1Lp0Jt0J,eAW
^f_color4 0ffff	aBMjAd,t0M,t0M,o1Kp0Et0M,eAW
^q 0qqiq	aBMjAd,t0K,t0K,o1Lp0Jt0J,eAW
^q_vector2 0qqqq	aBMjAd,t0K,t0K,o1Ip0Ct0K,eAW
^r 0rrir	aBMjAd,t0L,t0L,o1Lp0Jt0J,eAW
^r_vector3 0rrrr	aBMjAd,t0L,t0L,o1Jp0Dt0L,eAW
^s 0ssis	aBMjAd,t0M,t0M,o1Lp0Jt0J,eAW
^s_vector4 0ssss	aBMjAd,t0M,t0M,o1Kp0Et0M,eAW
^p 0ppip	aBMjAd,t00,t00,o1Lp0Jt0J,eAW
^g 0ggig	aBMjAd,t00,t00,o1Lp0Jt0J,eAW
^t 0ttit	aBMjAd,t00,t00,o1Lp0Jt0J,eAW
@modulo
=in1 in2|out
^i 0iii	aBMjBS,t0J,t1L,eAs
^e 0eee	aBMjBS,t0L,t1T,eAs
^f 0fff	aBMjBS,t0M,t1U,eAs
^q 0qqq	aBMjBS,t0K,t1S,eAs
^r 0rrr	aBMjBS,t0L,t1T,eAs
^s 0sss	aBMjBS,t0M,t1U,eAs
^eFA 0eie	aBMjBS,t0L,t1L,eAs
^fFA 0fif	aBMjBS,t0M,t1L,eAs
^qFA 0qiq	aBMjBS,t0K,t1L,eAs
^rFA 0rir	aBMjBS,t0L,t1L,eAs
^sFA 0sis	aBMjBS,t0M,t1L,eAs
@multiply
=in1 in2|out
~bsdfC 0aea	aBKf2LjBZ,f8pt00,f7qt1T
~bsdfF 0aia	aBKf2LjBZ,f8pt00,f7qt1L
~edfC 0beb	aBKf2MjBZ,f8rt00,f7qt1T
~edfF 0bib	aBKf2MjBZ,f8rt00,f7qt1L
~vdfC 0cec	aBKf2NjBZ,f8st00,f7qt1T
~vdfF 0cic	aBKf2NjBZ,f8st00,f7qt1L
^i 0iii	aBMjBS,t0J,t1L,eAs
^e 0eee	aBMjBS,t0L,t1T,eAs
^f 0fff	aBMjBS,t0M,t1U,eAs
^q 0qqq	aBMjBS,t0K,t1S,eAs
^r 0rrr	aBMjBS,t0L,t1T,eAs
^s 0sss	aBMjBS,t0M,t1U,eAs
^m 0mmm	aBMjBS,t1V,t1V,eAs
^n 0nnn	aBMjBS,t1W,t1W,eAs
^eFA 0eie	aBMjBS,t0L,t1L,eAs
^fFA 0fif	aBMjBS,t0M,t1L,eAs
^qFA 0qiq	aBMjBS,t0K,t1L,eAs
^rFA 0rir	aBMjBS,t0L,t1L,eAs
^sFA 0sis	aBMjBS,t0M,t1L,eAs
@noise2d
=amplitude pivot texcoord|out
^i 0iiqi	aBMjBc,t1L,t0J,dA9,c0J
^e 0riqe	aBMjBc,t1T,t0J,dA9,c0L
^f 0siqf	aBMjBc,t1U,t0J,dA9,c0M
^q 0qiqq	aBMjBc,t1S,t0J,dA9,c0K
^r 0riqr	aBMjBc,t1T,t0J,dA9,c0L
^s 0siqs	aBMjBc,t1U,t0J,dA9,c0M
^eFA 0iiqe	aBMjBc,t1L,t0J,dA9,c0L
^fFA 0iiqf	aBMjBc,t1L,t0J,dA9,c0M
^qFA 0iiqq	aBMjBc,t1L,t0J,dA9,c0K
^rFA 0iiqr	aBMjBc,t1L,t0J,dA9,c0L
^sFA 0iiqs	aBMjBc,t1L,t0J,dA9,c0M
@noise3d
=amplitude pivot position|out
^i 0iiri	aBMjBd,t1L,t0J,d7G,c0J
^e 0rire	aBMjBd,t1T,t0J,d7G,c0L
^f 0sirf	aBMjBd,t1U,t0J,d7G,c0M
^q 0qirq	aBMjBd,t1S,t0J,d7G,c0K
^r 0rirr	aBMjBd,t1T,t0J,d7G,c0L
^s 0sirs	aBMjBd,t1U,t0J,d7G,c0M
^eFA 0iire	aBMjBd,t1L,t0J,d7G,c0L
^fFA 0iirf	aBMjBd,t1L,t0J,d7G,c0M
^qFA 0iirq	aBMjBd,t1L,t0J,d7G,c0K
^rFA 0iirr	aBMjBd,t1L,t0J,d7G,c0L
^sFA 0iirs	aBMjBd,t1L,t0J,d7G,c0M
@normal
=space|out
^r 0or	aBMjAo,gBTtBX,c0T
@normalize
=in|out
^q 0qq	aBMjBS,t0K,eAr
^r 0rr	aBMjBS,t0L,eAr
^s 0ss	aBMjBS,t0M,eAr
@normalmap
=in scale normal tangent bitangent|out
^i 0rirrrr	aBMjBS,t0z,t1L,d6v,dA6,d36,eBV
^q 0rqrrrr	aBMjBS,t0z,t1S,d6v,dA6,d36,eBV
@not
=in|out
ND_logical_not 0dd	aBMjAe,tAn,cBl
@open_pbr_anisotropy
=roughness anisotropy|out
~ 0iiq	aBAf3rjBZ,t0J,t0J
@open_pbr_surface
=base_weight base_color base_diffuse_roughness base_metalness specular_weight specular_color specular_roughness specular_ior specular_roughness_anisotropy transmission_weight transmission_color transmission_depth transmission_scatter transmission_scatter_anisotropy transmission_dispersion_scale transmission_dispersion_abbe_number subsurface_weight subsurface_color subsurface_radius subsurface_radius_scale subsurface_scatter_anisotropy fuzz_weight fuzz_color fuzz_roughness coat_weight coat_color coat_roughness coat_roughness_anisotropy coat_ior coat_darkening thin_film_weight thin_film_thickness thin_film_ior emission_luminance emission_color geometry_opacity geometry_thin_walled geometry_normal geometry_coat_normal geometry_tangent geometry_coat_tangent|out
^p 0ieiiieiiiieieiiiieieiieiieiiiiiiiieidrrrrp 1.1.1*	aBAf74jBZ,f6lk2vl1Lm0Jn2zt1L,f3hk2vl1Jm0Dn2wt16,f7dk2vl1Lm0Jn2xt0J,f8Ck2vl1Lm0Jn2yt0J,f6pk8Hm0Jn8Qo1Lt1L,f3ik8Hl1Jm0Dn8Jt1F,f9Zk8Hl1Lm0Jn8Ot0s,f5Wk8Hm0Jn8Ko1rp1Lt1b,f99k8Hl1Lm0Jn8It0J,f6dk9ul1Lm0JnA4t0J,f41k9ul1Jm0Dn9wt1F,f8Fk9um0Jn9xo1Lt0J,f43k9ul1Jm0DnA2t06,f8vk9ul1Lm02n9vt0J,f6Ck9ul1Lm0JnA0t0J,f7Dk9um0Jn9zo25p24t1m,f6ek8Sl1Lm0Jn8Zt04,f9Pk8Sl1Jm0Dn8Ut16,f62k8Sm0Jn8Wo1Lt1L,f7Kk8Sl1Jm0Dn8Xt1Q,f45k8Sl1Lm02n8Tt0J,f9Sk57l1Lm0Jn5At0J,f92k57l1Jm0Dn58t1F,f9Xk57l1Lm0Jn59t0u,f9Tk3Ll1Lm0Jn3Wt0J,f8zk3Ll1Jm0Dn3Pt1F,f9Wk3Ll1Lm0Jn3Ut0J,f98k3Ll1Lm0Jn3Ot0J,f9Dk3Lm0Jn3Ro1rp1Lt1e,f6hk3Ll1Lm0Jn3Qt1L,f4Ik9il1Lm0Jn9lt04,f9ck9im0Jn9ko1Lt0u,f9Fk9im0Jn9jo1rp1Lt1a,f8xk4hm0Jn4jo1jt0J,f91k4hl1Jm0Dn4it1F,f9Rk5Dl1Cm04n71t1C,f5Nk5Dn9mtAn,d6vf5ek5Dn6u,d6vf5ik5Dn3S,dA6f5fk5Dn8m,dA6f5gk5Dn3V
@open_pbr_surface_to_standard_surface
=base_weight base_color base_diffuse_roughness base_metalness specular_weight specular_color specular_roughness specular_ior specular_roughness_anisotropy transmission_weight transmission_color transmission_depth transmission_scatter transmission_scatter_anisotropy transmission_dispersion_scale subsurface_weight subsurface_color subsurface_radius subsurface_radius_scale subsurface_scatter_anisotropy fuzz_weight fuzz_color fuzz_roughness coat_weight coat_color coat_roughness coat_roughness_anisotropy coat_ior coat_darkening thin_film_weight thin_film_thickness thin_film_ior emission_luminance emission_color geometry_opacity geometry_thin_walled|base_out base_color_out diffuse_roughness_out metalness_out specular_out specular_color_out specular_roughness_out specular_IOR_out specular_anisotropy_out transmission_out transmission_color_out transmission_depth_out transmission_scatter_out transmission_scatter_anisotropy_out transmission_dispersion_out subsurface_out subsurface_color_out subsurface_radius_out subsurface_scale_out subsurface_anisotropy_out sheen_out sheen_color_out sheen_roughness_out coat_out coat_color_out coat_roughness_out coat_anisotropy_out coat_IOR_out coat_affect_roughness_out thin_film_thickness_out thin_film_IOR_out emission_out emission_color_out opacity_out thin_walled_out
~ 0ieiiieiiiieieiiieieiieiieiiiiiiiieidieiiieiiiieieiiieeiiieiieiiiiiiieed	aBCjBj,t1L,t16,t0J,t0J,t1L,t1F,t0s,t1b,t0J,t0J,t1F,t0J,t06,t0J,t0J,t04,t16,t1L,t1Q,t0J,t0J,t1F,t0u,t0J,t1F,t0J,t0J,t1e,t1L,t04,t0u,t1a,t0J,t1F,t1C,tAn
@or
=in1 in2|out
ND_logical_or 0ddd	aBMjAe,tAn,tAn,eAs
@oren_nayar_diffuse_bsdf
=weight color roughness normal energy_compensation|out
~ 0ieirda	aBKf28jBZ,l1Lm0Jt1L,t0j,t0J,d6v,tAn
@osl_set_ci
=output_mode input_surfaceshader input_material input_BSDF input_EDF input_float input_color3 input_color4 input_vector2 input_vector3 input_vector4 input_integer input_boolean input_matrix33 input_matrix44 input_displacementshader|out_ci
~ 0jplabiefqrsjdmngl	aBL,c04,c00,c00,c00,c00,c00,c00,c00,c00,c00,c00,c00,c00,c00,c00,c00
@out
=fg bg mix|out
^f 0ffif	aBMjAd,t0M,t0M,t1L,eAW
@outside
=in mask|out
^i 0iii	aBMjAd,t0J,t0J,eAr
^e 0eie	aBMjAd,t0L,t0J,eAr
^f 0fif	aBMjAd,t0M,t0J,eAr
@over
=fg bg mix|out
^f 0ffif	aBMjAd,t0M,t0M,t1L,eAW
@overlay
=fg bg mix|out
^i 0iiii	aBMjAd,t0J,t0J,t1L,eAW
^e 0eeie	aBMjAd,t0L,t0L,t1L,eAW
^f 0ffif	aBMjAd,t0M,t0M,t1L,eAW
@place2d
=texcoord pivot scale rotate offset operationorder|out
^q 0qqqiqjq	aBMjBS,t0K,t0X,t1X,rAlsAUt0J,t0X,g7gh0At04,eBg
@plus
=fg bg mix|out
^i 0iiii	aBMjAd,t0J,t0J,t1L,eAW
^e 0eeie	aBMjAd,t0L,t0L,t1L,eAW
^f 0ffif	aBMjAd,t0M,t0M,t1L,eAW
@point_light
=position color intensity decay_rate|out
~ 0reiik	aBIf2FjBN,f69,f65,f67,f66t1l
@position
=space|out
^r 0or	aBMjAo,gBTtBX,c0L
@power
=in1 in2|out
^i 0iii	aBMjBS,t0J,t1L,eAs
^e 0eee	aBMjBS,t0L,t1T,eAs
^f 0fff	aBMjBS,t0M,t1U,eAs
^q 0qqq	aBMjBS,t0K,t1S,eAs
^r 0rrr	aBMjBS,t0L,t1T,eAs
^s 0sss	aBMjBS,t0M,t1U,eAs
^eFA 0eie	aBMjBS,t0L,t1L,eAs
^fFA 0fif	aBMjBS,t0M,t1L,eAs
^qFA 0qiq	aBMjBS,t0K,t1L,eAs
^rFA 0rir	aBMjBS,t0L,t1L,eAs
^sFA 0sis	aBMjBS,t0M,t1L,eAs
@premult
=in|out
^f 0ff	aBMjAd,t0P,eAr
@ramp
=texcoord type interpolation num_intervals interval1 color1 interval2 color2 interval3 color3 interval4 color4 interval5 color5 interval6 color6 interval7 color7 interval8 color8 interval9 color9 interval10 color10|out
~ 0qjjjififififififififififf	aBMjBc,dA9,gBfh0It04,gBQh0Ht1C,l1fm1kt1k,l1Cm04t04,l1Km0Et0F,l1Cm04t1C,l1Km0Et1K,l1Cm04t1C,l1Km0Et1K,l1Cm04t1C,l1Km0Et1K,l1Cm04t1C,l1Km0Et1K,l1Cm04t1C,l1Km0Et1K,l1Cm04t1C,l1Km0Et1K,l1Cm04t1C,l1Km0Et1K,l1Cm04t1C,l1Km0Et1K,l1Cm04t1C,l1Km0Et1K
@ramp4
=valuetl valuetr valuebl valuebr texcoord|out
^i 0iiiiqi	aBMjBc,t0J,t0J,t0J,t0J,dA9,c0J
^e 0eeeeqe	aBMjBc,t0L,t0L,t0L,t0L,dA9,c0L
^f 0ffffqf	aBMjBc,t0M,t0M,t0M,t0M,dA9,c0M
^q 0qqqqqq	aBMjBc,t0K,t0K,t0K,t0K,dA9,c0K
^r 0rrrrqr	aBMjBc,t0L,t0L,t0L,t0L,dA9,c0L
^s 0ssssqs	aBMjBc,t0M,t0M,t0M,t0M,dA9,c0M
@ramp_gradient
=x interval1 interval2 color1 color2 interpolation prev_color interval_num num_intervals|out
~ 0iiiffjfjjf	aBMjBc,l1Cm04t04,l1Cm04t04,l1Cm04t1C,l1Km0Et0F,l1Km0Et1K,gBQh0Ht1C,l1Km0Et0F,t1C,t1k
@ramplr
=valuel valuer texcoord|out
^i 0iiqi	aBMjBc,t0J,t0J,dA9,c0J
^e 0eeqe	aBMjBc,t0L,t0L,dA9,c0L
^f 0ffqf	aBMjBc,t0M,t0M,dA9,c0M
^q 0qqqq	aBMjBc,t0K,t0K,dA9,c0K
^r 0rrqr	aBMjBc,t0L,t0L,dA9,c0L
^s 0ssqs	aBMjBc,t0M,t0M,dA9,c0M
@ramptb
=valuet valueb texcoord|out
^i 0iiqi	aBMjBc,t0J,t0J,dA9,c0J
^e 0eeqe	aBMjBc,t0L,t0L,dA9,c0L
^f 0ffqf	aBMjBc,t0M,t0M,dA9,c0M
^q 0qqqq	aBMjBc,t0K,t0K,dA9,c0K
^r 0rrqr	aBMjBc,t0L,t0L,dA9,c0L
^s 0ssqs	aBMjBc,t0M,t0M,dA9,c0M
@randomcolor
=in huelow huehigh saturationlow saturationhigh brightnesslow brightnesshigh seed|out
^i 0iiiiiiije	aBMjBd,n5co1gp0Jt0J,n5Jo1Lp0Jt04,n5Io1Lp0Jt1C,n7ko1Lp0Jt17,n7jo1Lp0Jt1C,n35o1Lp0Jt1C,n34o1Lp0Jt1C,n7zt04
^j 0jiiiiiije	aBMjBd,n5co1fp04t04,n5Jo1Lp0Jt04,n5Io1Lp0Jt1C,n7ko1Lp0Jt17,n7jo1Lp0Jt1C,n35o1Lp0Jt1C,n34o1Lp0Jt1C,n7zt04
@randomfloat
=in min max seed|out
^i 0iiiji	aBMjBb,f5an5ct0J,f9Nn6Xt0J,f9Ln6Pt1L,f2Vn7zt04
^j 0jiiji	aBMjBb,n5ct04,n6Xt0J,n6Pt1L,n7zt04
@range
=in inlow inhigh gamma outlow outhigh doclamp|out
^i 0iiiiiidi	aBMjAT,t0J,t0J,t1L,t1L,t0J,t1L,tAn,eAr
^e 0eeeeeede	aBMjAT,t0L,t0L,t1T,t1T,t0L,t1T,tAn,eAr
^f 0ffffffdf	aBMjAT,t0M,t0M,t1U,t1U,t0M,t1U,tAn,eAr
^q 0qqqqqqdq	aBMjAT,t0K,t0K,t1S,t1S,t0K,t1S,tAn,eAr
^r 0rrrrrrdr	aBMjAT,t0L,t0L,t1T,t1T,t0L,t1T,tAn,eAr
^s 0ssssssds	aBMjAT,t0M,t0M,t1U,t1U,t0M,t1U,tAn,eAr
^eFA 0eiiiiide	aBMjAT,t0L,t0J,t1L,t1L,t0J,t1L,tAn,eAr
^fFA 0fiiiiidf	aBMjAT,t0M,t0J,t1L,t1L,t0J,t1L,tAn,eAr
^qFA 0qiiiiidq	aBMjAT,t0K,t0J,t1L,t1L,t0J,t1L,tAn,eAr
^rFA 0riiiiidr	aBMjAT,t0L,t0J,t1L,t1L,t0J,t1L,tAn,eAr
^sFA 0siiiiids	aBMjAT,t0M,t0J,t1L,t1L,t0J,t1L,tAn,eAr
@rec709_display_to_lin_rec709
=in|out
^e 0ee	aBHjAc,t0L
^f 0ff	aBHjAc,t0P
@reflect
=in normal|out
^r 0rrr	aBMf3pjBS,f5Pt1M,d6vf8f
@refract
=in normal ior|out
^r 0rrir	aBMf3qjBS,f5Pt1M,d6vf8f,f5Rt1L
@remap
=in inlow inhigh outlow outhigh|out
^i 0iiiiii	aBMjAT,t0J,t0J,t1L,t0J,t1L,eAr
^e 0eeeeee	aBMjAT,t0L,t0L,t1T,t0L,t1T,eAr
^f 0ffffff	aBMjAT,t0M,t0M,t1U,t0M,t1U,eAr
^q 0qqqqqq	aBMjAT,t0K,t0K,t1S,t0K,t1S,eAr
^r 0rrrrrr	aBMjAT,t0L,t0L,t1T,t0L,t1T,eAr
^s 0ssssss	aBMjAT,t0M,t0M,t1U,t0M,t1U,eAr
^eFA 0eiiiie	aBMjAT,t0L,t0J,t1L,t0J,t1L,eAr
^fFA 0fiiiif	aBMjAT,t0M,t0J,t1L,t0J,t1L,eAr
^qFA 0qiiiiq	aBMjAT,t0K,t0J,t1L,t0J,t1L,eAr
^rFA 0riiiir	aBMjAT,t0L,t0J,t1L,t0J,t1L,eAr
^sFA 0siiiis	aBMjAT,t0M,t0J,t1L,t0J,t1L,eAr
@rgbtohsv
=in|out
^e 0ee	aBMjAT,t0L,eAr
^f 0ff	aBMjAT,t0M,eAr
@rotate2d
=in amount|out
^q 0qiq	aBMjBS,t0K,rAlsAUt0J,eAr
@rotate3d
=in amount axis|out
^r 0rirr	aBMjBS,t0L,rAlsAUt0J,t0T,eAr
@roughness_anisotropy
=roughness anisotropy|out
~ 0iiq	aBKf39jBZ,t0J,t0J
@roughness_dual
=roughness|out
~ 0qq	aBKf37jBZ,t0K
@round
=in|out
^i 0ii	aBMjBS,t0J,eAr
^e 0ee	aBMjBS,t0L,eAr
^f 0ff	aBMjBS,t0M,eAr
^q 0qq	aBMjBS,t0K,eAr
^r 0rr	aBMjBS,t0L,eAr
^s 0ss	aBMjBS,t0M,eAr
^j 0ij	aBMjBS,t0J,eAr
@safepower
=in1 in2|out
^i 0iii	aBMjBS,t0J,t1L,eAs
^e 0eee	aBMjBS,t0L,t1T,eAs
^f 0fff	aBMjBS,t0M,t1U,eAs
^q 0qqq	aBMjBS,t0K,t1S,eAs
^r 0rrr	aBMjBS,t0L,t1T,eAs
^s 0sss	aBMjBS,t0M,t1U,eAs
^eFA 0eie	aBMjBS,t0L,t1L,eAs
^fFA 0fif	aBMjBS,t0M,t1L,eAs
^qFA 0qiq	aBMjBS,t0K,t1L,eAs
^rFA 0rir	aBMjBS,t0L,t1L,eAs
^sFA 0sis	aBMjBS,t0M,t1L,eAs
@saturate
=in amount lumacoeffs|out
^e 0eiee	aBMjAT,t0L,t1L,gASh0rt0q,eAr
^f 0fief	aBMjAT,t0M,t1L,gASh0rt0q,eAr
@screen
=fg bg mix|out
^i 0iiii	aBMjAd,t0J,t0J,t1L,eAW
^e 0eeie	aBMjAd,t0L,t0L,t1L,eAW
^f 0ffif	aBMjAd,t0M,t0M,t1L,eAW
@separate2
=in|outx outy
^q 0qii	aBMjAa,t0K,c0J,c0J
@separate3
=in|outr outg outb
^e 0eiii	aBMjAa,t0L,c0J,c0J,c0J
=in|outx outy outz
^r 1riii	aBMjAa,t0L,c0J,c0J,c0J
@separate4
=in|outr outg outb outa
^f 0fiiii	aBMjAa,t0M,c0J,c0J,c0J,c0J
=in|outx outy outz outw
^s 1siiii	aBMjAa,t0M,c0J,c0J,c0J,c0J
@sheen_bsdf
=weight color roughness normal mode|out
~ 0ieiroa	aBKf2HjBZ,l1Lm0Jt1L,t1T,t0s,d6v,gAjtAi
@sign
=in|out
^i 0ii	aBMjBS,t0J,eAr
^e 0ee	aBMjBS,t0L,eAr
^f 0ff	aBMjBS,t0M,eAr
^q 0qq	aBMjBS,t0K,eAr
^r 0rr	aBMjBS,t0L,eAr
^s 0ss	aBMjBS,t0M,eAr
@sin
=in|out
^i 0ii	aBMjBS,t0J,eAr
^q 0qq	aBMjBS,t0K,eAr
^r 0rr	aBMjBS,t0L,eAr
^s 0ss	aBMjBS,t0M,eAr
@smoothstep
=in low high|out
^i 0iiii	aBMjAT,t0J,t0J,t1L,eAr
^e 0eeee	aBMjAT,t0L,t0L,t1T,eAr
^f 0ffff	aBMjAT,t0M,t0M,t1U,eAr
^q 0qqqq	aBMjAT,t0K,t0K,t1S,eAr
^r 0rrrr	aBMjAT,t0L,t0L,t1T,eAr
^s 0ssss	aBMjAT,t0M,t0M,t1U,eAr
^eFA 0eiie	aBMjAT,t0L,t0J,t1L,eAr
^fFA 0fiif	aBMjAT,t0M,t0J,t1L,eAr
^qFA 0qiiq	aBMjAT,t0K,t0J,t1L,eAr
^rFA 0riir	aBMjAT,t0L,t0J,t1L,eAr
^sFA 0siis	aBMjAT,t0M,t0J,t1L,eAr
@splitlr
=valuel valuer center texcoord|out
^i 0iiiqi	aBMjBc,n61t0J,n7Wt0J,l1Lm0Jn3Et0u,dA9,c0J
^e 0eeiqe	aBMjBc,n61t0L,n7Wt0L,l1Lm0Jn3Et0u,dA9,c0L
^f 0ffiqf	aBMjBc,n61t0M,n7Wt0M,l1Lm0Jn3Et0u,dA9,c0M
^q 0qqiqq	aBMjBc,n61t0K,n7Wt0K,l1Lm0Jn3Et0u,dA9,c0K
^r 0rriqr	aBMjBc,n61t0L,n7Wt0L,l1Lm0Jn3Et0u,dA9,c0L
^s 0ssiqs	aBMjBc,n61t0M,n7Wt0M,l1Lm0Jn3Et0u,dA9,c0M
@splittb
=valuet valueb center texcoord|out
^i 0iiiqi	aBMjBc,n9qt0J,n33t0J,l1Lm0Jn3Et0u,dA9,c0J
^e 0eeiqe	aBMjBc,n9qt0L,n33t0L,l1Lm0Jn3Et0u,dA9,c0L
^f 0ffiqf	aBMjBc,n9qt0M,n33t0M,l1Lm0Jn3Et0u,dA9,c0M
^q 0qqiqq	aBMjBc,n9qt0K,n33t0K,l1Lm0Jn3Et0u,dA9,c0K
^r 0rriqr	aBMjBc,n9qt0L,n33t0L,l1Lm0Jn3Et0u,dA9,c0L
^s 0ssiqs	aBMjBc,n9qt0M,n33t0M,l1Lm0Jn3Et0u,dA9,c0M
@spot_light
=position direction color intensity decay_rate inner_angle outer_angle|out
~ 0rreiiiik	aBIf2GjBN,f69,f68,f65,f67,f66t1l,f5b,f76
@sqrt
=in|out
^i 0ii	aBMjBS,t0J,eAr
^q 0qq	aBMjBS,t0K,eAr
^r 0rr	aBMjBS,t0L,eAr
^s 0ss	aBMjBS,t0M,eAr
@srgb_displayp3_to_lin_rec709
=in|out
^e 0ee	aBHjAc,t0L
^f 0ff	aBHjAc,t0P
@srgb_texture_to_lin_rec709
=in|out
^e 0ee	aBHjAc,t0L
^f 0ff	aBHjAc,t0P
@standard_surface
=base base_color diffuse_roughness metalness specular specular_color specular_roughness specular_IOR specular_anisotropy specular_rotation transmission transmission_color transmission_depth transmission_scatter transmission_scatter_anisotropy transmission_dispersion transmission_extra_roughness subsurface subsurface_color subsurface_radius subsurface_scale subsurface_anisotropy sheen sheen_color sheen_roughness coat coat_color coat_roughness coat_anisotropy coat_rotation coat_IOR coat_normal coat_affect_color coat_affect_roughness thin_film_thickness thin_film_IOR emission emission_color opacity thin_walled normal tangent|out
^p 0ieiiieiiiiieieiiiieeiiieiieiiiiriiiiieedrrp 1.0.1*	aBBf2ui6rjBZ,f6kk2vl1Lm0Jn2vt1L,f3gk2vl1Jm0Dn2wt16,+f7ck2vl1Lm0Jn4Tt04,+f8Dk2vl1Lm0Jn6Tt04,+f6mk8Hl1Lm0Jn8Ht1C,+f3lk8Hl1Jm0Dn8Jt1F,+f9Zk8Hl1Lm0Jn8Ot0m,+f5Vk8Hm0Jn5Qo1rp1Lt1b,+f97k8Hl1Lm0Jn8It04,+f7ak8Hl1Lm0Jn8Nt04,+fA5k9ul1Lm0Jn9ut04,+f3mk9ul1Jm0Dn9wt1F,+f8Ek9um0Jn9xo1it04,+f7tk9ul1Jm0DnA2t06,+f8uk9ul1Lm0Jn9vt04,+f4Zk9um0Jn9yo1it04,+f2Uk9ul1Lm02nA1p0Jt04,+f8yk8Sl1Lm0Jn8St04,+f94k8Sl1Jm0Dn8Ut1F,+f9Mk8Sl1Jm0Dn8Wt1F,+f7nk8Sm0Jn8Yo1gt1C,+f96k8Sl1Lm02n8Tt04,+f9fk83l1Lm0Jn83t04,+f93k83l1Jm0Dn84t1F,+f9Yk83l1Lm0Jn85t0s,+f9ek3Ll1Lm0Jn3Lt04,+f90k3Ll1Jm0Dn3Pt1F,+f9Wk3Ll1Lm0Jn3Ut0g,+f8tk3Ll1Lm0Jn3Ot0J,+f9Vk3Ll1Lm0Jn3Tt0J,+f9Dk3Lm0Jn3Ro1rp1Lt1b,+d6vf5hk3Ln3X,+f47k3Ll1Cm04n3Mt04,+f46k3Ll1Cm04n3Nt04,+f9bk9im0Jn9ko1nt04,+f9Ek9im0Jn9jo1rp1Lt1b,+f8wk4hm0Jn4ho1Lt04,+f91k4hl1Jm0Dn4it1F,+f9Rk5Dl1Jm0Dn71t1F,+f5Mk5Dn9mtAn,+d6vf5ek5Dn6u,+dA6f5fk5Dn8n,+
^p_100 0ieiiieiiiiieieiiiieeiiieiieiiiiriiiiieedrrp 1.0.0	aBBf2ujBZ,f6kk2vl1Lm0Jn2vt14,f3gk2vl1Jm0Dn2wt1T,f7ck2vl1Lm0Jn4Tt04,f8Dk2vl1Lm0Jn6Tt04,f6mk8Hl1Lm0Jn8Ht1C,f3lk8Hl1Jm0Dn8Jt1F,f9Zk8Hl1Lm0Jn8Ot0m,f5Vk8Hm0Jn5Qo1rp1Lt1b,f97k8Hl1Lm0Jn8It04,f7ak8Hl1Lm0Jn8Nt04,fA5k9ul1Lm0Jn9ut04,f3mk9ul1Jm0Dn9wt1F,f8Ek9um0Jn9xo1it04,f7tk9ul1Jm0DnA2t06,f8uk9ul1Lm0Jn9vt04,f4Zk9um0Jn9yo1it04,f2Uk9ul1Lm02nA1p0Jt04,f8yk8Sl1Lm0Jn8St04,f94k8Sl1Jm0Dn8Ut1F,f9Mk8Sl1Jm0Dn8Wt1F,f7nk8Sm0Jn8Yo1gt1C,f96k8Sl1Lm02n8Tt04,f9fk83l1Lm0Jn83t04,f93k83l1Jm0Dn84t1F,f9Yk83l1Lm0Jn85t0s,f9ek3Ll1Lm0Jn3Lt04,f90k3Ll1Jm0Dn3Pt1F,f9Wk3Ll1Lm0Jn3Ut0g,f8tk3Ll1Lm0Jn3Ot0J,f9Vk3Ll1Lm0Jn3Tt0J,f9Dk3Lm0Jn3Ro1rp1Lt1b,d6vf5hk3Ln3X,f47k3Ll1Cm04n3Mt04,f46k3Ll1Cm04n3Nt04,f9bk9im0Jn9ko1nt04,f9Ek9im0Jn9jo1rp1Lt1b,f8wk4hm0Jn4ho1Lt04,f91k4hl1Jm0Dn4it1F,f9Rk5Dl1Jm0Dn71t1F,f5Mk5Dn9mtAn,d6vf5ek5Dn6u,dA6f5fk5Dn8n
@standard_surface_to_UsdPreviewSurface
=metalness base base_color specular specular_color specular_IOR specular_roughness coat coat_color coat_roughness subsurface subsurface_color emission emission_color opacity normal|diffuseColor_out emissiveColor_out metallic_out roughness_out clearcoat_out clearcoatRoughness_out opacity_out ior_out normal_out
~ 0iieieiiieiieieereeiiiiiir	aBFjBj,t04,t1C,t16,t1C,t1F,t1b,t0m,t04,t1F,t0g,t04,t1F,t04,t1F,t1F,t0z
@standard_surface_to_gltf_pbr
=base base_color metalness specular specular_color specular_anisotropy specular_rotation specular_roughness specular_IOR transmission transmission_color transmission_depth transmission_dispersion sheen sheen_color sheen_roughness coat coat_color coat_roughness emission emission_color normal tangent opacity thin_walled thin_film_thickness thin_film_IOR|base_color_out metallic_out roughness_out specular_out specular_color_out ior_out anisotropy_strength_out anisotropy_rotation_out transmission_out thickness_out attenuation_color_out attenuation_distance_out sheen_color_out sheen_roughness_out clearcoat_out clearcoat_roughness_out iridescence_out iridescence_ior_out iridescence_thickness_out dispersion_out emissive_out emissive_strength_out normal_out tangent_out alpha_out alpha_mode_out
~ 0ieiieiiiiieiiieiieiierrediieiiieiiiiieieiiiiiiieirrij	aBDjBj,t1C,t16,t04,t1C,t1F,t0J,t0J,t0m,t1b,t04,t1F,t04,t04,t04,t1F,t0s,t04,t06,t0g,t04,t1F,d6v,dA6,t1F,tAn,t0J,t1b
@standard_surface_to_open_pbr_surface
=base base_color diffuse_roughness metalness specular specular_color specular_roughness specular_IOR specular_anisotropy transmission transmission_color transmission_depth transmission_scatter transmission_scatter_anisotropy transmission_dispersion subsurface subsurface_color subsurface_radius subsurface_scale subsurface_anisotropy sheen sheen_color sheen_roughness coat coat_color coat_roughness coat_anisotropy coat_IOR coat_affect_roughness thin_film_thickness thin_film_IOR emission emission_color opacity thin_walled|base_weight_out base_color_out base_diffuse_roughness_out base_metalness_out specular_weight_out specular_color_out specular_roughness_out specular_ior_out specular_roughness_anisotropy_out transmission_weight_out transmission_color_out transmission_depth_out transmission_scatter_out transmission_scatter_anisotropy_out transmission_dispersion_scale_out subsurface_weight_out subsurface_color_out subsurface_radius_out subsurface_radius_scale_out subsurface_scatter_anisotropy_out fuzz_weight_out fuzz_color_out fuzz_roughness_out coat_weight_out coat_color_out coat_roughness_out coat_roughness_anisotropy_out coat_ior_out coat_darkening_out thin_film_weight_out thin_film_thickness_out thin_film_ior_out emission_luminance_out emission_color_out geometry_opacity_out geometry_thin_walled_out
~ 0ieiiieiiiieieiiieeiiieiieiiiiiiieedieiiieiiiieieiiieieiieiieiiiiiiiieid	aBEjBj,t14,t1T,t04,t04,t1C,t1F,t0m,t1b,t04,t04,t1F,t04,t06,t04,t04,m0Jt04,t1F,t1F,t1C,t04,m0Jt04,t1F,t0s,t04,t1F,t0g,t0J,t1b,t04,t04,t1b,t04,t1F,t1F,tAn
@subsurface_bsdf
=weight color radius anisotropy normal|out
~ 0ieeira	aBKf2RjBZ,l1Lm0Jt1L,t0j,t1T,t0J,d6v
@subtract
=in1 in2|out
^i 0iii	aBMjBS,t0J,t0J,eAs
^j 0jjj	aBMjBS,t04,t04,eAs
^e 0eee	aBMjBS,t0L,t0L,eAs
^f 0fff	aBMjBS,t0M,t0M,eAs
^q 0qqq	aBMjBS,t0K,t0K,eAs
^r 0rrr	aBMjBS,t0L,t0L,eAs
^s 0sss	aBMjBS,t0M,t0M,eAs
^m 0mmm	aBMjBS,t1V,t0Y,eAs
^n 0nnn	aBMjBS,t1W,t0Z,eAs
^eFA 0eie	aBMjBS,t0L,t0J,eAs
^fFA 0fif	aBMjBS,t0M,t0J,eAs
^qFA 0qiq	aBMjBS,t0K,t0J,eAs
^rFA 0rir	aBMjBS,t0L,t0J,eAs
^sFA 0sis	aBMjBS,t0M,t0J,eAs
^mFA 0mim	aBMjBS,t1V,t0J,eAs
^nFA 0nin	aBMjBS,t1W,t0J,eAs
@surface
=bsdf edf opacity thin_walled|out
~ 0abidp	aBKf2CjBZ,f4ft00,f4et00,f8bt1L,f75tAn
@surface_unlit
=emission emission_color transmission transmission_color opacity|out
~ 0ieieip	aBMf3tjBe,f8dt1L,f8et1J,f8it0J,f8jt1J,f8ct1L
@surfacematerial
=surfaceshader backsurfaceshader displacementshader|out
~ 0ppgl	aBMjBR,t00,t00,t00
@switch
=in1 in2 in3 in4 in5 in6 in7 in8 in9 in10 which|out
^i 0iiiiiiiiiiii	aBMjAe,t0J,t0J,t0J,t0J,t0J,t0J,t0J,t0J,t0J,t0J,t0J,eAs
^e 0eeeeeeeeeeie	aBMjAe,t0L,t0L,t0L,t0L,t0L,t0L,t0L,t0L,t0L,t0L,t0J,eAs
^f 0ffffffffffif	aBMjAe,t0M,t0M,t0M,t0M,t0M,t0M,t0M,t0M,t0M,t0M,t0J,eAs
^q 0qqqqqqqqqqiq	aBMjAe,t0K,t0K,t0K,t0K,t0K,t0K,t0K,t0K,t0K,t0K,t0J,eAs
^r 0rrrrrrrrrrir	aBMjAe,t0L,t0L,t0L,t0L,t0L,t0L,t0L,t0L,t0L,t0L,t0J,eAs
^s 0ssssssssssis	aBMjAe,t0M,t0M,t0M,t0M,t0M,t0M,t0M,t0M,t0M,t0M,t0J,eAs
^m 0mmmmmmmmmmim	aBMjAe,t0N,t0N,t0N,t0N,t0N,t0N,t0N,t0N,t0N,t0N,t0J,eAs
^n 0nnnnnnnnnnin	aBMjAe,t0O,t0O,t0O,t0O,t0O,t0O,t0O,t0O,t0O,t0O,t0J,eAs
^iI 0iiiiiiiiiiji	aBMjAe,t0J,t0J,t0J,t0J,t0J,t0J,t0J,t0J,t0J,t0J,t04,eAs
^eI 0eeeeeeeeeeje	aBMjAe,t0L,t0L,t0L,t0L,t0L,t0L,t0L,t0L,t0L,t0L,t04,eAs
^fI 0ffffffffffjf	aBMjAe,t0M,t0M,t0M,t0M,t0M,t0M,t0M,t0M,t0M,t0M,t04,eAs
^qI 0qqqqqqqqqqjq	aBMjAe,t0K,t0K,t0K,t0K,t0K,t0K,t0K,t0K,t0K,t0K,t04,eAs
^rI 0rrrrrrrrrrjr	aBMjAe,t0L,t0L,t0L,t0L,t0L,t0L,t0L,t0L,t0L,t0L,t04,eAs
^sI 0ssssssssssjs	aBMjAe,t0M,t0M,t0M,t0M,t0M,t0M,t0M,t0M,t0M,t0M,t04,eAs
^mI 0mmmmmmmmmmjm	aBMjAe,t0N,t0N,t0N,t0N,t0N,t0N,t0N,t0N,t0N,t0N,t04,eAs
^nI 0nnnnnnnnnnjn	aBMjAe,t0O,t0O,t0O,t0O,t0O,t0O,t0O,t0O,t0O,t0O,t04,eAs
@tan
=in|out
^i 0ii	aBMjBS,t0J,eAr
^q 0qq	aBMjBS,t0K,eAr
^r 0rr	aBMjBS,t0L,eAr
^s 0ss	aBMjBS,t0M,eAr
@tangent
=space index|out
^r 0ojr	aBMjAo,gBTtBX,t04,c1M
@texcoord
=index|out
^q 0jq	aBMjAo,t04,c0K
^r 0jr	aBMjAo,t04,c0L
@tiledcircles
=texcoord uvtiling uvoffset size staggered|out
^e 0qqqide	aBMjBc,dA9,t1S,t0K,t0u,tAn
@tiledcloverleafs
=texcoord uvtiling uvoffset size staggered|out
^e 0qqqide	aBMjBc,dA9,t1S,t0K,t0u,tAn
@tiledhexagons
=texcoord uvtiling uvoffset size staggered|out
^e 0qqqide	aBMjBc,dA9,t1S,t0K,t0u,tAn
@tiledimage
=file default texcoord uvtiling uvoffset realworldimagesize realworldtilesize filtertype framerange frameoffset frameendaction|out
^i 0hiqqqqqoojoi	aBMjBh,t00,t0J,dA9,t1S,t0K,sAmt1S,sAmt1S,gAbtBP,t00,t04,gAhtAf,c0J
^e 0heqqqqqoojoe	aBMjBh,t00,t0L,dA9,t1S,t0K,sAmt1S,sAmt1S,gAbtBP,t00,t04,gAhtAf,c0L
^f 0hfqqqqqoojof	aBMjBh,t00,t0M,dA9,t1S,t0K,sAmt1S,sAmt1S,gAbtBP,t00,t04,gAhtAf,c0M
^q 0hqqqqqqoojoq	aBMjBh,t00,t0K,dA9,t1S,t0K,sAmt1S,sAmt1S,gAbtBP,t00,t04,gAhtAf,c0K
^r 0hrqqqqqoojor	aBMjBh,t00,t0L,dA9,t1S,t0K,sAmt1S,sAmt1S,gAbtBP,t00,t04,gAhtAf,c0L
^s 0hsqqqqqoojos	aBMjBh,t00,t0M,dA9,t1S,t0K,sAmt1S,sAmt1S,gAbtBP,t00,t04,gAhtAf,c0M
@time
=fps|out
^i 0ii	aBMjAV,t1o,c0J
@transformmatrix
=in mat|out
^qM3 0qmq	aBMjBS,t0K,t1V,eAr
^r 0rmr	aBMjBS,t0L,t1V,eAr
^rM4 0rnr	aBMjBS,t0L,t1W,eAr
^s 0sns	aBMjBS,t0M,t1W,eAr
@transformnormal
=in fromspace tospace|out
^r 0roor	aBMjBS,t0Q,t00,t00,eAr
@transformpoint
=in fromspace tospace|out
^r 0roor	aBMjBS,t0L,t00,t00,eAr
@transformvector
=in fromspace tospace|out
^r 0roor	aBMjBS,t0L,t00,t00,eAr
@translucent_bsdf
=weight color normal|out
~ 0iera	aBKf29jBZ,l1Lm0Jt1L,t1T,d6v
@transpose
=in|out
^m 0mm	aBMjBS,t1V,eAr
^n 0nn	aBMjBS,t1W,eAr
@trianglewave
=in|out
^i 0ii	aBMjBS,t04
@triplanarprojection
=filex filey filez layerx layery layerz default position normal upaxis blend filtertype framerange frameoffset frameendaction|out
^i 0hhhoooirrjioojoi	aBMjBi,t00,t00,t00,t00,t00,t00,t0J,d7G,d6s,gARh0Ht1k,l1Lm0Jt1L,gAbtBP,t00,t04,gAhtAf,c0J
^e 0hhhoooerrjioojoe	aBMjBi,t00,t00,t00,t00,t00,t00,t0L,d7G,d6s,gARh0Ht1k,l1Lm0Jt1L,gAbtBP,t00,t04,gAhtAf,c0L
^f 0hhhooofrrjioojof	aBMjBi,t00,t00,t00,t00,t00,t00,t0M,d7G,d6s,gARh0Ht1k,l1Lm0Jt1L,gAbtBP,t00,t04,gAhtAf,c0M
^q 0hhhoooqrrjioojoq	aBMjBi,t00,t00,t00,t00,t00,t00,t0K,d7G,d6s,gARh0Ht1k,l1Lm0Jt1L,gAbtBP,t00,t04,gAhtAf,c0K
^r 0hhhooorrrjioojor	aBMjBi,t00,t00,t00,t00,t00,t00,t0L,d7G,d6s,gARh0Ht1k,l1Lm0Jt1L,gAbtBP,t00,t04,gAhtAf,c0L
^s 0hhhooosrrjioojos	aBMjBi,t00,t00,t00,t00,t00,t00,t0M,d7G,d6s,gARh0Ht1k,l1Lm0Jt1L,gAbtBP,t00,t04,gAhtAf,c0M
@unifiednoise2d
=texcoord freq offset jitter outmin outmax clampoutput octaves lacunarity diminish type style|out
^i 0qqqiiidjiijji	aBMjBc,dA9f9Gk3n,f2ak3nn55t1E,f87k3nn6zt05,f2Yk3nn5po1Lp0Jt1C,f9Kk7Hn78t04,f9Ck7Hn77t1C,f3Gk7Hn3FtBl,f9Ok51n6yt1q,f9Ak51n5qt1k,f9Uk51n4Wo1Lp0Jt0u,f6Rg7Ch0Ik3nn6to1qp04t04,f81g4ch0GnAQt04,c0J
@unifiednoise3d
=position freq offset jitter outmin outmax clampoutput octaves lacunarity diminish type style|out
^i 0rrriiidjiijji	aBMjBd,d7Gf9Hk3n,f2bk3nn55t1F,f88k3nn6zt06,f2Yk3nn5po1Lp0Jt1C,f9Kk7Hn78t04,f9Ck7Hn77t1C,f3Gk7Hn3FtBl,f9Ok51n6yt1q,f9Ak51n5qt1k,f9Uk51n4Wo1Lp0Jt0u,f6Rg7Ch0Ik3nn6to1qp04t04,f81g4ch0GnAQt04,c0J
@uniform_edf
=color|out
~ 0eb	aBKf2kjBZ,t1T
@unpremult
=in|out
^f 0ff	aBMjAd,t0P,eAr
@viewdirection
=space|out
^r 0or	aBJjBW,gBTtBm,c0Q
@volume
=vdf edf|out
~ 0cbt	aBKf2DjBZ,fAHt00,f4kt00
@volumematerial
=volumeshader|out
~ 0tl	aBMjBR,t00
@worleynoise2d
=texcoord jitter style|out
^i 0qiji	aBMjBc,dA9,t1L,g4ch0Gn3Dt04,c0J
^q 0qijq	aBMjBc,dA9,t1L,g4ch0Gn3Dt04,c0K
^r 0qijr	aBMjBc,dA9,t1L,g4ch0Gn3Dt04,c0L
@worleynoise3d
=position jitter style|out
^i 0riji	aBMjBd,d7G,t1L,g4ch0Gn3Dt04,c0J
^q 0rijq	aBMjBd,d7G,t1L,g4ch0Gn3Dt04,c0K
^r 0rijr	aBMjBd,d7G,t1L,g4ch0Gn3Dt04,c0L
@xor
=in1 in2|out
ND_logical_xor 0ddd	aBMjAe,tAn,tAn,eAs
";
