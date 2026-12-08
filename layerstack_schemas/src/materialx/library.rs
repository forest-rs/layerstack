// Copyright Contributors to the MaterialX Project
// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0

//! Every `MaterialX` `<nodedef>` signature of the bundled libraries,
//! generated from `materialx/standard.mtlx` with `attributes.txt`.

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

/// The hash an attribute table made with this library names in its
/// header: FNV-1a (64-bit) of `STANDARD_LIBRARY`, then of the table
/// past its header line.
pub(super) const LIBRARY_HASH: u64 = 0x560a_16e8_1e3c_b046;

/// Every `<nodedef>` of the bundled `MaterialX` libraries, by node,
/// in the packed form `super::standard_library` reads.
pub(super) static STANDARD_LIBRARY: &str = r"@LamaAdd
=material1 material2 weight1 weight2|out
ND_lama_add_bsdf 0aaiia 1.0*
ND_lama_add_edf 0bbiib 1.0*
@LamaConductor
=tint fresnelMode IOR extinction reflectivity edgeColor roughness normal anisotropy anisotropyDirection anisotropyRotation|out
ND_lama_conductor 0ejrreeiriria 1.0*
@LamaDielectric
=reflectionTint transmissionTint fresnelMode IOR reflectivity roughness normal anisotropy direction rotation absorptionColor absorptionRadius scatterColor scatterAnisotropy|out
ND_lama_dielectric 0eejiiiririeieia 1.0*
@LamaDiffuse
=color roughness normal energyCompensation|out
ND_lama_diffuse 0eiria 1.0*
@LamaEmission
=color|out
ND_lama_emission 0eb 1.0*
@LamaGeneralizedSchlick
=reflectionTint transmissionTint fresnelMode IOR reflectivity reflectivity90 reflectivityProfile roughness normal anisotropy anisotropyDirection anisotropyRotation absorptionColor absorptionRadius scatterColor scatterAnisotropy|out
ND_lama_generalized_schlick 0eejreeiiririeieia 1.0*
@LamaIridescence
=roughness anisotropy anisotropyDirection anisotropyRotation relativeFilmThickness minFilmThickness maxFilmThickness filmIOR|out
ND_lama_iridescence 0iiriiiiia 1.0*
@LamaLayer
=materialTop materialBase topMix topThickness|out
ND_lama_layer_bsdf 0aaiia 1.0*
@LamaMix
=material1 material2 mix|out
ND_lama_mix_bsdf 0aaia 1.0*
ND_lama_mix_edf 0bbib 1.0*
@LamaSSS
=color normal sssRadius sssScale sssMode sssIOR sssAnisotropy sssBleed sssFollowTopology sssSubset sssContinuationRays sssUnitLength mode albedoInversionMethod|out
ND_lama_sss 0ereijiiiiojijja 1.0*
@LamaSheen
=color roughness normal|out
ND_lama_sheen 0eira 1.0*
@LamaSurface
=materialFront materialBack presence|out
ND_lama_surface 0aail 1.0*
@LamaTranslucent
=color roughness normal energyCompensation|out
ND_lama_translucent 0eiria 1.0*
@UsdPreviewSurface
=diffuseColor emissiveColor useSpecularWorkflow specularColor metallic roughness clearcoat clearcoatRoughness opacity opacityMode opacityThreshold ior normal displacement occlusion|out
^p 0eejeiiiiijiiriip 2.6*
@UsdPrimvarReader
=varname fallback|out
^j 0ojj
^d 0odd
^o 0ooo
^h 0ohh
^i 0oii
^q 0oqq
^r 0orr
^s 0oss
@UsdTransform2d
=in rotation scale translation|out
~ 0qiqqq
@UsdUVTexture
=file st wrapS wrapT fallback scale bias|r g b a rgb rgba
~ 0hqoofffiiiief 2.2
=file st wrapS wrapT fallback scale bias|r g b a rgb
~23 1hqoofffiiiie 2.3*
@absorption_vdf
=absorption|out
~ 0rc
@absval
=in|out
^i 0ii
^e 0ee
^f 0ff
^q 0qq
^r 0rr
^s 0ss
@acescg_to_lin_rec709
=in|out
^e 0ee
^f 0ff
@acos
=in|out
^i 0ii
^q 0qq
^r 0rr
^s 0ss
@add
=in1 in2|out
~bsdf 0aaa
~edf 0bbb
~vdf 0ccc
^i 0iii
^j 0jjj
^e 0eee
^f 0fff
^q 0qqq
^r 0rrr
^s 0sss
^m 0mmm
^n 0nnn
^eFA 0eie
^fFA 0fif
^qFA 0qiq
^rFA 0rir
^sFA 0sis
^mFA 0mim
^nFA 0nin
@adobergb_to_lin_rec709
=in|out
^e 0ee
^f 0ff
@and
=in1 in2|out
ND_logical_and 0ddd
@anisotropic_vdf
=absorption scattering anisotropy|out
~ 0rric
@artistic_ior
=reflectivity edge_color|ior extinction
~ 0eeee
@asin
=in|out
^i 0ii
^q 0qq
^r 0rr
^s 0ss
@atan2
=iny inx|out
^i 0iii
^q 0qqq
^r 0rrr
^s 0sss
@bitangent
=space index|out
^r 0ojr
@blackbody
=temperature|out
~ 0ie
@blur
=in size filtertype|out
^i 0iioi
^e 0eioe
^f 0fiof
^q 0qioq
^r 0rior
^s 0sios
@bump
=height scale normal tangent bitangent|out
^r 0iirrrr
@burley_diffuse_bsdf
=weight color roughness normal|out
~ 0ieira
@burn
=fg bg mix|out
^i 0iiii
^e 0eeie
^f 0ffif
@ceil
=in|out
^i 0ii
^e 0ee
^f 0ff
^q 0qq
^r 0rr
^s 0ss
^j 0ij
@cellnoise2d
=texcoord|out
^i 0qi
@cellnoise3d
=position|out
^i 0ri
@checkerboard
=color1 color2 uvtiling uvoffset texcoord|out
^e 0eeqqqe
@chiang_hair_absorption_from_color
=color azimuthal_roughness|absorption
~ 0eir
@chiang_hair_bsdf
=tint_R tint_TT tint_TRT ior roughness_R roughness_TT roughness_TRT cuticle_angle absorption_coefficient normal curve_direction|out
~ 0eeeiqqqirrra
@chiang_hair_roughness
=longitudinal azimuthal scale_TT scale_TRT|roughness_R roughness_TT roughness_TRT
~ 0iiiiqqq
@circle
=texcoord center radius|out
^i 0qqii
@clamp
=in low high|out
^i 0iiii
^e 0eeee
^f 0ffff
^q 0qqqq
^r 0rrrr
^s 0ssss
^eFA 0eiie
^fFA 0fiif
^qFA 0qiiq
^rFA 0riir
^sFA 0siis
@cloverleaf
=texcoord center radius|out
^i 0qqii
@colorcorrect
=in hue saturation gamma lift gain contrast contrastpivot exposure|out
^e 0eiiiiiiiie
^f 0fiiiiiiiif
@combine2
=in1 in2|out
^q 0iiq
^fCF 0eif
^sVF 0ris
^sVV 0qqs
@combine3
=in1 in2 in3|out
^e 0iiie
^r 0iiir
@combine4
=in1 in2 in3 in4|out
^f 0iiiif
^s 0iiiis
@conductor_bsdf
=weight ior extinction roughness retroreflective thinfilm_thickness thinfilm_ior normal tangent distribution|out
~ 0ieeqdiirroa
@conical_edf
=color normal inner_angle outer_angle|out
~ 0eriib
@constant
=value|out
^i 0ii
^e 0ee
^f 0ff
^q 0qq
^r 0rr
^s 0ss
^d 0dd
^j 0jj
^m 0mm
^n 0nn
^o 0oo
^h 0hh
@contrast
=in amount pivot|out
^i 0iiii
^e 0eeee
^f 0ffff
^q 0qqqq
^r 0rrrr
^s 0ssss
^eFA 0eiie
^fFA 0fiif
^qFA 0qiiq
^rFA 0riir
^sFA 0siis
@convert
=in|out
^i_color3 0ie
^i_color4 0if
^i_vector2 0iq
^i_vector3 0ir
^i_vector4 0is
^e_color4 0ef
^e_vector2 0eq
^e_vector3 0er
^e_vector4 0es
^f_color3 0fe
^f_vector2 0fq
^f_vector3 0fr
^f_vector4 0fs
^q_color3 0qe
^q_color4 0qf
^q_vector3 0qr
^q_vector4 0qs
^r_color3 0re
^r_color4 0rf
^r_vector2 0rq
^r_vector4 0rs
^s_color3 0se
^s_color4 0sf
^s_vector2 0sq
^s_vector3 0sr
^d_float 0di
^d_color3 0de
^d_color4 0df
^d_vector2 0dq
^d_vector3 0dr
^d_vector4 0ds
^d_integer 0dj
^j_float 0ji
^j_color3 0je
^j_color4 0jf
^j_vector2 0jq
^j_vector3 0jr
^j_vector4 0js
^j_boolean 0jd
^e_surfaceshader 0ep 1.0*
^f_surfaceshader 0fp 1.0*
^i_surfaceshader 0ip 1.0*
^q_surfaceshader 0qp 1.0*
^r_surfaceshader 0rp 1.0*
^s_surfaceshader 0sp 1.0*
^j_surfaceshader 0jp 1.0*
^d_surfaceshader 0dp 1.0*
@cos
=in|out
^i 0ii
^q 0qq
^r 0rr
^s 0ss
@creatematrix
=in1 in2 in3|out
^r_matrix33 0rrrm
=in1 in2 in3 in4|out
^r_matrix44 1rrrrn
^s_matrix44 1ssssn
@crosshatch
=texcoord uvtiling uvoffset thickness staggered|out
^e 0qqqide
@crossproduct
=in1 in2|out
^r 0rrr
@deon_hair_absorption_from_melanin
=melanin_concentration melanin_redness eumelanin_color pheomelanin_color|absorption
~ 0iieer
@determinant
=in|out
^m 0mi
^n 0ni
@dielectric_bsdf
=weight tint ior roughness retroreflective thinfilm_thickness thinfilm_ior normal tangent distribution scatter_mode|out
~ 0ieiqdiirrooa
@difference
=fg bg mix|out
^i 0iiii
^e 0eeie
^f 0ffif
@directional_light
=direction color intensity|out
~ 0reik
@disjointover
=fg bg mix|out
^f 0ffif
@disney_principled
=baseColor metallic roughness anisotropic specular specularTint sheen sheenTint clearcoat clearcoatGloss specTrans ior subsurface subsurfaceDistance|out
~ 0eiiiiiiiiiiiiep
@displacement
=displacement scale|out
^i 0iig
^r 0rig
@distance
=in1 in2|out
^q 0qqi
^r 0rri
^s 0ssi
@divide
=in1 in2|out
^i 0iii
^e 0eee
^f 0fff
^q 0qqq
^r 0rrr
^s 0sss
^m 0mmm
^n 0nnn
^eFA 0eie
^fFA 0fif
^qFA 0qiq
^rFA 0rir
^sFA 0sis
@dodge
=fg bg mix|out
^i 0iiii
^e 0eeie
^f 0ffif
@dot
=in note|out
^i 0ioi
^e 0eoe
^f 0fof
^q 0qoq
^r 0ror
^s 0sos
^d 0dod
^j 0joj
^m 0mom
^n 0non
^o 0ooo
^h 0hoh
^p 0pop
^g 0gog
^t 0tot
^k 0kok
@dotproduct
=in1 in2|out
^q 0qqi
^r 0rri
^s 0ssi
@exp
=in|out
^i 0ii
^q 0qq
^r 0rr
^s 0ss
@extract
=in index|out
^e 0eji
^f 0fji
^q 0qji
^r 0rji
^s 0sji
^m 0mjr
^n 0njs
@facingratio
=viewdirection normal faceforward invert|out
^i 0rrddi
@flake2d
=size roughness coverage texcoord normal tangent bitangent|id rand presence flakenormal
~ 0iiiqrrrjiir
@flake3d
=size roughness coverage position normal tangent bitangent|id rand presence flakenormal
~ 0iiirrrrjiir
@floor
=in|out
^i 0ii
^e 0ee
^f 0ff
^q 0qq
^r 0rr
^s 0ss
^j 0ij
@fract
=in|out
^i 0ii
^e 0ee
^f 0ff
^q 0qq
^r 0rr
^s 0ss
@fractal2d
=amplitude octaves lacunarity diminish texcoord|out
^i 0ijiiqi
^e 0rjiiqe
^f 0sjiiqf
^q 0qjiiqq
^r 0rjiiqr
^s 0sjiiqs
^eFA 0ijiiqe
^fFA 0ijiiqf
^qFA 0ijiiqq
^rFA 0ijiiqr
^sFA 0ijiiqs
@fractal3d
=amplitude octaves lacunarity diminish position|out
^i 0ijiiri
^e 0rjiire
^f 0sjiirf
^q 0qjiirq
^r 0rjiirr
^s 0sjiirs
^eFA 0ijiire
^fFA 0ijiirf
^qFA 0ijiirq
^rFA 0ijiirr
^sFA 0ijiirs
@frame
=|out
^i 0i
@g18_rec709_to_lin_rec709
=in|out
^e 0ee
^f 0ff
@g22_ap1_to_lin_rec709
=in|out
^e 0ee
^f 0ff
@g22_rec709_to_lin_rec709
=in|out
^e 0ee
^f 0ff
@generalized_schlick_bsdf
=weight color0 color82 color90 exponent roughness retroreflective thinfilm_thickness thinfilm_ior normal tangent distribution scatter_mode|out
~ 0ieeeiqdiirrooa
@generalized_schlick_edf
=color0 color90 exponent base|out
~ 0eeibb
@geomcolor
=index|out
^i 0ji
^e 0je
^f 0jf
@geompropvalue
=geomprop default|out
^j 0ojj
^d 0odd
^i 0oii
^e 0oee
^f 0off
^q 0oqq
^r 0orr
^s 0oss
@geompropvalueuniform
=geomprop default|out
^o 0ooo
^h 0ohh
@glossiness_anisotropy
=glossiness anisotropy|out
~ 0iiq
@gltf_anisotropy_image
=file default texcoord pivot scale rotate offset operationorder uaddressmode vaddressmode filtertype anisotropy_strength anisotropy_rotation|anisotropy_strength_out anisotropy_rotation_out
~ 0hrqqqiqjoooiiii 1.0*
@gltf_colorimage
=file default texcoord pivot scale rotate offset operationorder uaddressmode vaddressmode filtertype color geomcolor|outcolor outa
~ 0hfqqqiqjoooffei 1.0*
@gltf_image
=file factor default texcoord pivot scale rotate offset operationorder uaddressmode vaddressmode filtertype|out
^e_color3_1_0 0heeqqqiqjoooe 1.0*
^f_color4_1_0 0hffqqqiqjooof 1.0*
^i_float_1_0 0hiiqqqiqjoooi 1.0*
=file default texcoord pivot scale rotate offset operationorder uaddressmode vaddressmode filtertype|out
^r_vector3_1_0 1hrqqqiqjooor 1.0*
@gltf_iridescence_thickness
=file default texcoord pivot scale rotate offset uaddressmode vaddressmode filtertype thicknessMin thicknessMax|out
^i_1_0 0hrqqqiqoooiii 1.0*
@gltf_normalmap
=file default texcoord pivot scale rotate offset operationorder uaddressmode vaddressmode filtertype|out
^r_1_0 0hrqqqiqjooor 1.0*
@gltf_pbr
=base_color metallic roughness normal tangent occlusion transmission specular specular_color ior alpha alpha_mode alpha_cutoff iridescence iridescence_ior iridescence_thickness sheen_color sheen_roughness clearcoat clearcoat_roughness clearcoat_normal emissive emissive_strength thickness attenuation_distance attenuation_color anisotropy_strength anisotropy_rotation dispersion|out
^p 0eiirriiieiijiiiieiiireiiieiiip 2.0.1*
@gooch_shade
=warm_color cool_color specular_intensity shininess light_direction|out
~ 0eeiire
@grid
=texcoord uvtiling uvoffset thickness staggered|out
^e 0qqqide
@heighttonormal
=in scale texcoord|out
^r 0iiqr
@hexagon
=texcoord center radius|out
^i 0qqii
@hextiledimage
=file default texcoord tiling rotation rotationrange scale scalerange offset offsetrange falloff falloffcontrast lumacoeffs|out
^e 0heqqiqiqiqiiee
^f 0hfqqiqiqiqiief
@hextilednormalmap
=file default texcoord tiling rotation rotationrange scale scalerange offset offsetrange falloff strength flip_g normal tangent bitangent|out
^r 0hrqqiqiqiqiidrrrr
@hsvadjust
=in amount|out
^e 0ere
^f 0frf
@hsvtorgb
=in|out
^e 0ee
^f 0ff
@ifequal
=value1 value2 in1 in2|out
^i 0iiiii
^j 0iijjj
^e 0iieee
^f 0iifff
^q 0iiqqq
^r 0iirrr
^s 0iisss
^m 0iimmm
^n 0iinnn
=value1 value2|out
^d 1iid
^iI 0jjiii
^jI 0jjjjj
^eI 0jjeee
^fI 0jjfff
^qI 0jjqqq
^rI 0jjrrr
^sI 0jjsss
^mI 0jjmmm
^nI 0jjnnn
^dI 1jjd
^iB 0ddiii
^jB 0ddjjj
^eB 0ddeee
^fB 0ddfff
^qB 0ddqqq
^rB 0ddrrr
^sB 0ddsss
^mB 0ddmmm
^nB 0ddnnn
^dB 1ddd
@ifgreater
=value1 value2 in1 in2|out
^i 0iiiii
^j 0iijjj
^e 0iieee
^f 0iifff
^q 0iiqqq
^r 0iirrr
^s 0iisss
^m 0iimmm
^n 0iinnn
=value1 value2|out
^d 1iid
^iI 0jjiii
^jI 0jjjjj
^eI 0jjeee
^fI 0jjfff
^qI 0jjqqq
^rI 0jjrrr
^sI 0jjsss
^mI 0jjmmm
^nI 0jjnnn
^dI 1jjd
@ifgreatereq
=value1 value2 in1 in2|out
^i 0iiiii
^j 0iijjj
^e 0iieee
^f 0iifff
^q 0iiqqq
^r 0iirrr
^s 0iisss
^m 0iimmm
^n 0iinnn
=value1 value2|out
^d 1iid
^iI 0jjiii
^jI 0jjjjj
^eI 0jjeee
^fI 0jjfff
^qI 0jjqqq
^rI 0jjrrr
^sI 0jjsss
^mI 0jjmmm
^nI 0jjnnn
^dI 1jjd
@image
=file layer default texcoord uaddressmode vaddressmode filtertype framerange frameoffset frameendaction|out
^i 0hoiqoooojoi
^e 0hoeqoooojoe
^f 0hofqoooojof
^q 0hoqqoooojoq
^r 0horqoooojor
^s 0hosqoooojos
@in
=fg bg mix|out
^f 0ffif
@inside
=in mask|out
^i 0iii
^e 0eie
^f 0fif
@invert
=in amount|out
^i 0iii
^e 0eee
^f 0fff
^q 0qqq
^r 0rrr
^s 0sss
^eFA 0eie
^fFA 0fif
^qFA 0qiq
^rFA 0rir
^sFA 0sis
@invertmatrix
=in|out
^m 0mm
^n 0nn
@latlongimage
=file default viewdir rotation|out
~ 0herie
@layer
=top base|out
~bsdf 0aaa
~vdf 0aca
@light
=edf intensity exposure|out
~ 0biik
@lin_adobergb_to_lin_rec709
=in|out
^e 0ee
^f 0ff
@lin_displayp3_to_lin_rec709
=in|out
^e 0ee
^f 0ff
@line
=texcoord center radius point1 point2|out
^i 0qqiqqi
@ln
=in|out
^i 0ii
^q 0qq
^r 0rr
^s 0ss
@luminance
=in lumacoeffs|out
^e 0eee
^f 0fef
@magnitude
=in|out
^q 0qi
^r 0ri
^s 0si
@mask
=fg bg mix|out
^f 0ffif
@matte
=fg bg mix|out
^f 0ffif
@max
=in1 in2|out
^i 0iii
^e 0eee
^f 0fff
^q 0qqq
^r 0rrr
^s 0sss
^eFA 0eie
^fFA 0fif
^qFA 0qiq
^rFA 0rir
^sFA 0sis
@measured_edf
=color normal file|out
~ 0erhb
@min
=in1 in2|out
^i 0iii
^e 0eee
^f 0fff
^q 0qqq
^r 0rrr
^s 0sss
^eFA 0eie
^fFA 0fif
^qFA 0qiq
^rFA 0rir
^sFA 0sis
@minus
=fg bg mix|out
^i 0iiii
^e 0eeie
^f 0ffif
@mix
=fg bg mix|out
~bsdf 0aaia
~edf 0bbib
~vdf 0ccic
^i 0iiii
^e 0eeie
^e_color3 0eeee
^f 0ffif
^f_color4 0ffff
^q 0qqiq
^q_vector2 0qqqq
^r 0rrir
^r_vector3 0rrrr
^s 0ssis
^s_vector4 0ssss
^p 0ppip
^g 0ggig
^t 0ttit
@modulo
=in1 in2|out
^i 0iii
^e 0eee
^f 0fff
^q 0qqq
^r 0rrr
^s 0sss
^eFA 0eie
^fFA 0fif
^qFA 0qiq
^rFA 0rir
^sFA 0sis
@multiply
=in1 in2|out
~bsdfC 0aea
~bsdfF 0aia
~edfC 0beb
~edfF 0bib
~vdfC 0cec
~vdfF 0cic
^i 0iii
^e 0eee
^f 0fff
^q 0qqq
^r 0rrr
^s 0sss
^m 0mmm
^n 0nnn
^eFA 0eie
^fFA 0fif
^qFA 0qiq
^rFA 0rir
^sFA 0sis
@noise2d
=amplitude pivot texcoord|out
^i 0iiqi
^e 0riqe
^f 0siqf
^q 0qiqq
^r 0riqr
^s 0siqs
^eFA 0iiqe
^fFA 0iiqf
^qFA 0iiqq
^rFA 0iiqr
^sFA 0iiqs
@noise3d
=amplitude pivot position|out
^i 0iiri
^e 0rire
^f 0sirf
^q 0qirq
^r 0rirr
^s 0sirs
^eFA 0iire
^fFA 0iirf
^qFA 0iirq
^rFA 0iirr
^sFA 0iirs
@normal
=space|out
^r 0or
@normalize
=in|out
^q 0qq
^r 0rr
^s 0ss
@normalmap
=in scale normal tangent bitangent|out
^i 0rirrrr
^q 0rqrrrr
@not
=in|out
ND_logical_not 0dd
@open_pbr_anisotropy
=roughness anisotropy|out
~ 0iiq
@open_pbr_surface
=base_weight base_color base_diffuse_roughness base_metalness specular_weight specular_color specular_roughness specular_ior specular_roughness_anisotropy transmission_weight transmission_color transmission_depth transmission_scatter transmission_scatter_anisotropy transmission_dispersion_scale transmission_dispersion_abbe_number subsurface_weight subsurface_color subsurface_radius subsurface_radius_scale subsurface_scatter_anisotropy fuzz_weight fuzz_color fuzz_roughness coat_weight coat_color coat_roughness coat_roughness_anisotropy coat_ior coat_darkening thin_film_weight thin_film_thickness thin_film_ior emission_luminance emission_color geometry_opacity geometry_thin_walled geometry_normal geometry_coat_normal geometry_tangent geometry_coat_tangent|out
^p 0ieiiieiiiieieiiiieieiieiieiiiiiiiieidrrrrp 1.1.1*
@open_pbr_surface_to_standard_surface
=base_weight base_color base_diffuse_roughness base_metalness specular_weight specular_color specular_roughness specular_ior specular_roughness_anisotropy transmission_weight transmission_color transmission_depth transmission_scatter transmission_scatter_anisotropy transmission_dispersion_scale subsurface_weight subsurface_color subsurface_radius subsurface_radius_scale subsurface_scatter_anisotropy fuzz_weight fuzz_color fuzz_roughness coat_weight coat_color coat_roughness coat_roughness_anisotropy coat_ior coat_darkening thin_film_weight thin_film_thickness thin_film_ior emission_luminance emission_color geometry_opacity geometry_thin_walled|base_out base_color_out diffuse_roughness_out metalness_out specular_out specular_color_out specular_roughness_out specular_IOR_out specular_anisotropy_out transmission_out transmission_color_out transmission_depth_out transmission_scatter_out transmission_scatter_anisotropy_out transmission_dispersion_out subsurface_out subsurface_color_out subsurface_radius_out subsurface_scale_out subsurface_anisotropy_out sheen_out sheen_color_out sheen_roughness_out coat_out coat_color_out coat_roughness_out coat_anisotropy_out coat_IOR_out coat_affect_roughness_out thin_film_thickness_out thin_film_IOR_out emission_out emission_color_out opacity_out thin_walled_out
~ 0ieiiieiiiieieiiieieiieiieiiiiiiiieidieiiieiiiieieiiieeiiieiieiiiiiiieed
@or
=in1 in2|out
ND_logical_or 0ddd
@oren_nayar_diffuse_bsdf
=weight color roughness normal energy_compensation|out
~ 0ieirda
@osl_set_ci
=output_mode input_surfaceshader input_material input_BSDF input_EDF input_float input_color3 input_color4 input_vector2 input_vector3 input_vector4 input_integer input_boolean input_matrix33 input_matrix44 input_displacementshader|out_ci
~ 0jplabiefqrsjdmngl
@out
=fg bg mix|out
^f 0ffif
@outside
=in mask|out
^i 0iii
^e 0eie
^f 0fif
@over
=fg bg mix|out
^f 0ffif
@overlay
=fg bg mix|out
^i 0iiii
^e 0eeie
^f 0ffif
@place2d
=texcoord pivot scale rotate offset operationorder|out
^q 0qqqiqjq
@plus
=fg bg mix|out
^i 0iiii
^e 0eeie
^f 0ffif
@point_light
=position color intensity decay_rate|out
~ 0reiik
@position
=space|out
^r 0or
@power
=in1 in2|out
^i 0iii
^e 0eee
^f 0fff
^q 0qqq
^r 0rrr
^s 0sss
^eFA 0eie
^fFA 0fif
^qFA 0qiq
^rFA 0rir
^sFA 0sis
@premult
=in|out
^f 0ff
@ramp
=texcoord type interpolation num_intervals interval1 color1 interval2 color2 interval3 color3 interval4 color4 interval5 color5 interval6 color6 interval7 color7 interval8 color8 interval9 color9 interval10 color10|out
~ 0qjjjififififififififififf
@ramp4
=valuetl valuetr valuebl valuebr texcoord|out
^i 0iiiiqi
^e 0eeeeqe
^f 0ffffqf
^q 0qqqqqq
^r 0rrrrqr
^s 0ssssqs
@ramp_gradient
=x interval1 interval2 color1 color2 interpolation prev_color interval_num num_intervals|out
~ 0iiiffjfjjf
@ramplr
=valuel valuer texcoord|out
^i 0iiqi
^e 0eeqe
^f 0ffqf
^q 0qqqq
^r 0rrqr
^s 0ssqs
@ramptb
=valuet valueb texcoord|out
^i 0iiqi
^e 0eeqe
^f 0ffqf
^q 0qqqq
^r 0rrqr
^s 0ssqs
@randomcolor
=in huelow huehigh saturationlow saturationhigh brightnesslow brightnesshigh seed|out
^i 0iiiiiiije
^j 0jiiiiiije
@randomfloat
=in min max seed|out
^i 0iiiji
^j 0jiiji
@range
=in inlow inhigh gamma outlow outhigh doclamp|out
^i 0iiiiiidi
^e 0eeeeeede
^f 0ffffffdf
^q 0qqqqqqdq
^r 0rrrrrrdr
^s 0ssssssds
^eFA 0eiiiiide
^fFA 0fiiiiidf
^qFA 0qiiiiidq
^rFA 0riiiiidr
^sFA 0siiiiids
@rec709_display_to_lin_rec709
=in|out
^e 0ee
^f 0ff
@reflect
=in normal|out
^r 0rrr
@refract
=in normal ior|out
^r 0rrir
@remap
=in inlow inhigh outlow outhigh|out
^i 0iiiiii
^e 0eeeeee
^f 0ffffff
^q 0qqqqqq
^r 0rrrrrr
^s 0ssssss
^eFA 0eiiiie
^fFA 0fiiiif
^qFA 0qiiiiq
^rFA 0riiiir
^sFA 0siiiis
@rgbtohsv
=in|out
^e 0ee
^f 0ff
@rotate2d
=in amount|out
^q 0qiq
@rotate3d
=in amount axis|out
^r 0rirr
@roughness_anisotropy
=roughness anisotropy|out
~ 0iiq
@roughness_dual
=roughness|out
~ 0qq
@round
=in|out
^i 0ii
^e 0ee
^f 0ff
^q 0qq
^r 0rr
^s 0ss
^j 0ij
@safepower
=in1 in2|out
^i 0iii
^e 0eee
^f 0fff
^q 0qqq
^r 0rrr
^s 0sss
^eFA 0eie
^fFA 0fif
^qFA 0qiq
^rFA 0rir
^sFA 0sis
@saturate
=in amount lumacoeffs|out
^e 0eiee
^f 0fief
@screen
=fg bg mix|out
^i 0iiii
^e 0eeie
^f 0ffif
@separate2
=in|outx outy
^q 0qii
@separate3
=in|outr outg outb
^e 0eiii
=in|outx outy outz
^r 1riii
@separate4
=in|outr outg outb outa
^f 0fiiii
=in|outx outy outz outw
^s 1siiii
@sheen_bsdf
=weight color roughness normal mode|out
~ 0ieiroa
@sign
=in|out
^i 0ii
^e 0ee
^f 0ff
^q 0qq
^r 0rr
^s 0ss
@sin
=in|out
^i 0ii
^q 0qq
^r 0rr
^s 0ss
@smoothstep
=in low high|out
^i 0iiii
^e 0eeee
^f 0ffff
^q 0qqqq
^r 0rrrr
^s 0ssss
^eFA 0eiie
^fFA 0fiif
^qFA 0qiiq
^rFA 0riir
^sFA 0siis
@splitlr
=valuel valuer center texcoord|out
^i 0iiiqi
^e 0eeiqe
^f 0ffiqf
^q 0qqiqq
^r 0rriqr
^s 0ssiqs
@splittb
=valuet valueb center texcoord|out
^i 0iiiqi
^e 0eeiqe
^f 0ffiqf
^q 0qqiqq
^r 0rriqr
^s 0ssiqs
@spot_light
=position direction color intensity decay_rate inner_angle outer_angle|out
~ 0rreiiiik
@sqrt
=in|out
^i 0ii
^q 0qq
^r 0rr
^s 0ss
@srgb_displayp3_to_lin_rec709
=in|out
^e 0ee
^f 0ff
@srgb_texture_to_lin_rec709
=in|out
^e 0ee
^f 0ff
@standard_surface
=base base_color diffuse_roughness metalness specular specular_color specular_roughness specular_IOR specular_anisotropy specular_rotation transmission transmission_color transmission_depth transmission_scatter transmission_scatter_anisotropy transmission_dispersion transmission_extra_roughness subsurface subsurface_color subsurface_radius subsurface_scale subsurface_anisotropy sheen sheen_color sheen_roughness coat coat_color coat_roughness coat_anisotropy coat_rotation coat_IOR coat_normal coat_affect_color coat_affect_roughness thin_film_thickness thin_film_IOR emission emission_color opacity thin_walled normal tangent|out
^p 0ieiiieiiiiieieiiiieeiiieiieiiiiriiiiieedrrp 1.0.1*
^p_100 0ieiiieiiiiieieiiiieeiiieiieiiiiriiiiieedrrp 1.0.0
@standard_surface_to_UsdPreviewSurface
=metalness base base_color specular specular_color specular_IOR specular_roughness coat coat_color coat_roughness subsurface subsurface_color emission emission_color opacity normal|diffuseColor_out emissiveColor_out metallic_out roughness_out clearcoat_out clearcoatRoughness_out opacity_out ior_out normal_out
~ 0iieieiiieiieieereeiiiiiir
@standard_surface_to_gltf_pbr
=base base_color metalness specular specular_color specular_anisotropy specular_rotation specular_roughness specular_IOR transmission transmission_color transmission_depth transmission_dispersion sheen sheen_color sheen_roughness coat coat_color coat_roughness emission emission_color normal tangent opacity thin_walled thin_film_thickness thin_film_IOR|base_color_out metallic_out roughness_out specular_out specular_color_out ior_out anisotropy_strength_out anisotropy_rotation_out transmission_out thickness_out attenuation_color_out attenuation_distance_out sheen_color_out sheen_roughness_out clearcoat_out clearcoat_roughness_out iridescence_out iridescence_ior_out iridescence_thickness_out dispersion_out emissive_out emissive_strength_out normal_out tangent_out alpha_out alpha_mode_out
~ 0ieiieiiiiieiiieiieiierrediieiiieiiiiieieiiiiiiieirrij
@standard_surface_to_open_pbr_surface
=base base_color diffuse_roughness metalness specular specular_color specular_roughness specular_IOR specular_anisotropy transmission transmission_color transmission_depth transmission_scatter transmission_scatter_anisotropy transmission_dispersion subsurface subsurface_color subsurface_radius subsurface_scale subsurface_anisotropy sheen sheen_color sheen_roughness coat coat_color coat_roughness coat_anisotropy coat_IOR coat_affect_roughness thin_film_thickness thin_film_IOR emission emission_color opacity thin_walled|base_weight_out base_color_out base_diffuse_roughness_out base_metalness_out specular_weight_out specular_color_out specular_roughness_out specular_ior_out specular_roughness_anisotropy_out transmission_weight_out transmission_color_out transmission_depth_out transmission_scatter_out transmission_scatter_anisotropy_out transmission_dispersion_scale_out subsurface_weight_out subsurface_color_out subsurface_radius_out subsurface_radius_scale_out subsurface_scatter_anisotropy_out fuzz_weight_out fuzz_color_out fuzz_roughness_out coat_weight_out coat_color_out coat_roughness_out coat_roughness_anisotropy_out coat_ior_out coat_darkening_out thin_film_weight_out thin_film_thickness_out thin_film_ior_out emission_luminance_out emission_color_out geometry_opacity_out geometry_thin_walled_out
~ 0ieiiieiiiieieiiieeiiieiieiiiiiiieedieiiieiiiieieiiieieiieiieiiiiiiiieid
@subsurface_bsdf
=weight color radius anisotropy normal|out
~ 0ieeira
@subtract
=in1 in2|out
^i 0iii
^j 0jjj
^e 0eee
^f 0fff
^q 0qqq
^r 0rrr
^s 0sss
^m 0mmm
^n 0nnn
^eFA 0eie
^fFA 0fif
^qFA 0qiq
^rFA 0rir
^sFA 0sis
^mFA 0mim
^nFA 0nin
@surface
=bsdf edf opacity thin_walled|out
~ 0abidp
@surface_unlit
=emission emission_color transmission transmission_color opacity|out
~ 0ieieip
@surfacematerial
=surfaceshader backsurfaceshader displacementshader|out
~ 0ppgl
@switch
=in1 in2 in3 in4 in5 in6 in7 in8 in9 in10 which|out
^i 0iiiiiiiiiiii
^e 0eeeeeeeeeeie
^f 0ffffffffffif
^q 0qqqqqqqqqqiq
^r 0rrrrrrrrrrir
^s 0ssssssssssis
^m 0mmmmmmmmmmim
^n 0nnnnnnnnnnin
^iI 0iiiiiiiiiiji
^eI 0eeeeeeeeeeje
^fI 0ffffffffffjf
^qI 0qqqqqqqqqqjq
^rI 0rrrrrrrrrrjr
^sI 0ssssssssssjs
^mI 0mmmmmmmmmmjm
^nI 0nnnnnnnnnnjn
@tan
=in|out
^i 0ii
^q 0qq
^r 0rr
^s 0ss
@tangent
=space index|out
^r 0ojr
@texcoord
=index|out
^q 0jq
^r 0jr
@tiledcircles
=texcoord uvtiling uvoffset size staggered|out
^e 0qqqide
@tiledcloverleafs
=texcoord uvtiling uvoffset size staggered|out
^e 0qqqide
@tiledhexagons
=texcoord uvtiling uvoffset size staggered|out
^e 0qqqide
@tiledimage
=file default texcoord uvtiling uvoffset realworldimagesize realworldtilesize filtertype framerange frameoffset frameendaction|out
^i 0hiqqqqqoojoi
^e 0heqqqqqoojoe
^f 0hfqqqqqoojof
^q 0hqqqqqqoojoq
^r 0hrqqqqqoojor
^s 0hsqqqqqoojos
@time
=fps|out
^i 0ii
@transformmatrix
=in mat|out
^qM3 0qmq
^r 0rmr
^rM4 0rnr
^s 0sns
@transformnormal
=in fromspace tospace|out
^r 0roor
@transformpoint
=in fromspace tospace|out
^r 0roor
@transformvector
=in fromspace tospace|out
^r 0roor
@translucent_bsdf
=weight color normal|out
~ 0iera
@transpose
=in|out
^m 0mm
^n 0nn
@trianglewave
=in|out
^i 0ii
@triplanarprojection
=filex filey filez layerx layery layerz default position normal upaxis blend filtertype framerange frameoffset frameendaction|out
^i 0hhhoooirrjioojoi
^e 0hhhoooerrjioojoe
^f 0hhhooofrrjioojof
^q 0hhhoooqrrjioojoq
^r 0hhhooorrrjioojor
^s 0hhhooosrrjioojos
@unifiednoise2d
=texcoord freq offset jitter outmin outmax clampoutput octaves lacunarity diminish type style|out
^i 0qqqiiidjiijji
@unifiednoise3d
=position freq offset jitter outmin outmax clampoutput octaves lacunarity diminish type style|out
^i 0rrriiidjiijji
@uniform_edf
=color|out
~ 0eb
@unpremult
=in|out
^f 0ff
@viewdirection
=space|out
^r 0or
@volume
=vdf edf|out
~ 0cbt
@volumematerial
=volumeshader|out
~ 0tl
@worleynoise2d
=texcoord jitter style|out
^i 0qiji
^q 0qijq
^r 0qijr
@worleynoise3d
=position jitter style|out
^i 0riji
^q 0rijq
^r 0rijr
@xor
=in1 in2|out
ND_logical_xor 0ddd
";
