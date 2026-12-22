//! Property and keyword tables. Everything about a longhand (storage class,
//! inheritance, initial value, accepted keywords) is one row here.
macro_rules! keywords { ($($id:ident $s:literal)*) => {
    #[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)] #[repr(u16)] pub enum K { $($id),* }
    pub static K_NAMES: &[&str] = &[$($s),*];
    impl K { pub fn parse(s: &str) -> Option<K> { Some(match s { $($s => K::$id,)* _ => return None }) } pub fn s(self) -> &'static str { K_NAMES[self as usize] } }
} }
keywords! {
    Auto "auto" None "none" Normal "normal" Inherit "inherit" Block "block" Inline "inline" InlineBlock "inline-block" Flex "flex" InlineFlex "inline-flex" Grid "grid" InlineGrid "inline-grid" Contents "contents" ListItem "list-item" FlowRoot "flow-root"
    Table "table" InlineTable "inline-table" TableRow "table-row" TableCell "table-cell" TableRowGroup "table-row-group" TableHeaderGroup "table-header-group" TableFooterGroup "table-footer-group" TableColumn "table-column" TableColumnGroup "table-column-group" TableCaption "table-caption"
    Static "static" Relative "relative" Absolute "absolute" Fixed "fixed" Sticky "sticky" Left "left" Right "right" Both "both" InlineStart "inline-start" InlineEnd "inline-end" Visible "visible" Hidden "hidden" Collapse "collapse" Scroll "scroll" Clip "clip" ContentBox "content-box" BorderBox "border-box" PaddingBox "padding-box"
    Solid "solid" Dashed "dashed" Dotted "dotted" Double "double" Groove "groove" Ridge "ridge" Inset "inset" Outset "outset" Wavy "wavy" Italic "italic" Oblique "oblique" Start "start" End "end" Center "center" Justify "justify" MatchParent "match-parent" Uppercase "uppercase" Lowercase "lowercase" Capitalize "capitalize"
    Nowrap "nowrap" Pre "pre" PreWrap "pre-wrap" PreLine "pre-line" BreakSpaces "break-spaces" BreakAll "break-all" KeepAll "keep-all" BreakWord "break-word" Anywhere "anywhere" Outside "outside" Inside "inside" Row "row" RowReverse "row-reverse" Column "column" ColumnReverse "column-reverse" Wrap "wrap" WrapReverse "wrap-reverse"
    FlexStart "flex-start" FlexEnd "flex-end" SpaceBetween "space-between" SpaceAround "space-around" SpaceEvenly "space-evenly" Stretch "stretch" Baseline "baseline" SelfStart "self-start" SelfEnd "self-end" Legacy "legacy" Separate "separate" Top "top" Bottom "bottom" Show "show" Hide "hide" Fill "fill" Contain "contain" Cover "cover" ScaleDown "scale-down"
    Ltr "ltr" Rtl "rtl" HorizontalTb "horizontal-tb" VerticalRl "vertical-rl" VerticalLr "vertical-lr" All "all" Text "text" Ellipsis "ellipsis" Local "local" Isolate "isolate" Button "button" Textfield "textfield" Horizontal "horizontal" Vertical "vertical" Smooth "smooth" RowDense "row dense" ColumnDense "column dense" Nonzero "nonzero" Evenodd "evenodd" Butt "butt" Round "round" Square "square" Miter "miter" Bevel "bevel" Middle "middle" SmallCaps "small-caps" Flat "flat" Preserve3d "preserve-3d" Balance "balance" Pretty "pretty" Manual "manual"
    Sub "sub" Super "super" TextTop "text-top" TextBottom "text-bottom" MinContent "min-content" MaxContent "max-content" FitContent "fit-content" Content "content" Thin "thin" Medium "medium" Thick "thick"
    Disc "disc" Circle "circle" SquareL "-square" Decimal "decimal" DecimalLeadingZero "decimal-leading-zero" LowerAlpha "lower-alpha" UpperAlpha "upper-alpha" LowerLatin "lower-latin" UpperLatin "upper-latin" LowerRoman "lower-roman" UpperRoman "upper-roman" LowerGreek "lower-greek" DisclosureOpen "disclosure-open" DisclosureClosed "disclosure-closed"
    Pointer "pointer" Default "default" Move "move" Wait "wait" Help "help" Progress "progress" NotAllowed "not-allowed" Crosshair "crosshair" Grab "grab" Grabbing "grabbing" ZoomIn "zoom-in" ZoomOut "zoom-out" ColResize "col-resize" RowResize "row-resize" NResize "n-resize" EResize "e-resize" SResize "s-resize" WResize "w-resize" NeResize "ne-resize" NwResize "nw-resize" SeResize "se-resize" SwResize "sw-resize" EwResize "ew-resize" NsResize "ns-resize" NoDrop "no-drop" Copy "copy" Alias "alias" ContextMenu "context-menu" VerticalText "vertical-text" AllScroll "all-scroll" Cell "cell"
    Multiply "multiply" Screen "screen" Overlay "overlay" Darken "darken" Lighten "lighten" ColorDodge "color-dodge" ColorBurn "color-burn" HardLight "hard-light" SoftLight "soft-light" Difference "difference" Exclusion "exclusion" Hue "hue" Saturation "saturation" Color "color" Luminosity "luminosity" PlusLighter "plus-lighter"
    First "first baseline" Last "last baseline" OptLegibility "optimizelegibility" OptSpeed "optimizespeed" GeomPrecision "geometricprecision" WebkitBox "-webkit-box" WebkitInlineBox "-webkit-inline-box" WebkitCenter "-webkit-center" Avoid "avoid" Page "page" Plaintext "plaintext" Embed "embed" Override "bidi-override" IsolateOverride "isolate-override" Subpixel "subpixel-antialiased" Antialiased "antialiased" Light "light" Dark "dark" VisiblePainted "visiblepainted" Stroke "stroke" BoundingBox "bounding-box" TextArea "textarea" Menulist "menulist" Checkbox "checkbox" Radio "radio" Searchfield "searchfield" Cut "-cut" Slice "slice" Clone "clone"
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ty {
    Kw,
    Len,
    Col,
    Num,
    Misc,
    Short,
}
macro_rules! props { ($($id:ident $s:literal $ty:ident $inh:literal $spec:literal)*) => {
    #[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, PartialOrd, Ord)] #[repr(u8)] pub enum P { $($id),* }
    pub static PROPS: &[(P, &str, Ty, bool, &str)] = &[$((P::$id, $s, Ty::$ty, $inh == 1, $spec)),*];
    fn find(s: &str) -> Option<P> { Some(match s { $($s => P::$id,)* _ => return None }) }
} }
// Rows are grouped by storage class; Style indexes its arrays by the offset
// from the first property of the class.
props! {
    Display "display" Kw 0 "inline block inline-block none flex inline-flex grid inline-grid contents list-item flow-root table inline-table table-row table-cell table-row-group table-header-group table-footer-group table-column table-column-group table-caption -webkit-box -webkit-inline-box"
    Position "position" Kw 0 "static relative absolute fixed sticky"
    Float "float" Kw 0 "none left right inline-start inline-end"
    Clear "clear" Kw 0 "none left right both inline-start inline-end"
    Visibility "visibility" Kw 1 "visible hidden collapse"
    OverflowX "overflow-x" Kw 0 "visible hidden scroll auto clip overlay"
    OverflowY "overflow-y" Kw 0 "visible hidden scroll auto clip overlay"
    BoxSizing "box-sizing" Kw 0 "content-box border-box"
    BorderTopStyle "border-top-style" Kw 0 "none hidden solid dashed dotted double groove ridge inset outset"
    BorderRightStyle "border-right-style" Kw 0 "none hidden solid dashed dotted double groove ridge inset outset"
    BorderBottomStyle "border-bottom-style" Kw 0 "none hidden solid dashed dotted double groove ridge inset outset"
    BorderLeftStyle "border-left-style" Kw 0 "none hidden solid dashed dotted double groove ridge inset outset"
    OutlineStyle "outline-style" Kw 0 "none auto hidden solid dashed dotted double groove ridge inset outset"
    FontStyle "font-style" Kw 1 "normal italic oblique"
    TextAlign "text-align" Kw 1 "start end left right center justify match-parent -webkit-center"
    TextTransform "text-transform" Kw 1 "none uppercase lowercase capitalize"
    WhiteSpace "white-space" Kw 1 "normal nowrap pre pre-wrap pre-line break-spaces"
    WordBreak "word-break" Kw 1 "normal break-all keep-all break-word"
    OverflowWrap "overflow-wrap" Kw 1 "normal break-word anywhere"
    ListStylePosition "list-style-position" Kw 1 "outside inside"
    ListStyleType "list-style-type" Kw 1 "disc none circle square decimal decimal-leading-zero lower-alpha upper-alpha lower-latin upper-latin lower-roman upper-roman lower-greek disclosure-open disclosure-closed"
    FlexDirection "flex-direction" Kw 0 "row row-reverse column column-reverse"
    FlexWrap "flex-wrap" Kw 0 "nowrap wrap wrap-reverse"
    JustifyContent "justify-content" Kw 0 "normal flex-start flex-end center space-between space-around space-evenly start end left right stretch"
    JustifyItems "justify-items" Kw 0 "legacy normal stretch start end center flex-start flex-end left right baseline self-start self-end"
    JustifySelf "justify-self" Kw 0 "auto normal stretch start end center flex-start flex-end left right baseline self-start self-end"
    AlignContent "align-content" Kw 0 "normal flex-start flex-end center space-between space-around space-evenly start end stretch baseline"
    AlignItems "align-items" Kw 0 "normal stretch start end center flex-start flex-end baseline self-start self-end"
    AlignSelf "align-self" Kw 0 "auto normal stretch start end center flex-start flex-end baseline self-start self-end"
    BorderCollapse "border-collapse" Kw 1 "separate collapse"
    TableLayout "table-layout" Kw 0 "auto fixed"
    CaptionSide "caption-side" Kw 1 "top bottom"
    EmptyCells "empty-cells" Kw 1 "show hide"
    ObjectFit "object-fit" Kw 0 "fill contain cover none scale-down"
    Direction "direction" Kw 1 "ltr rtl"
    WritingMode "writing-mode" Kw 1 "horizontal-tb vertical-rl vertical-lr"
    UnicodeBidi "unicode-bidi" Kw 0 "normal embed isolate bidi-override isolate-override plaintext"
    PointerEvents "pointer-events" Kw 1 "auto none all visible visiblepainted fill stroke bounding-box"
    UserSelect "user-select" Kw 1 "auto none text all contain"
    TextOverflow "text-overflow" Kw 0 "clip ellipsis"
    TextDecorationStyle "text-decoration-style" Kw 0 "solid double dotted dashed wavy"
    BackgroundAttachment "background-attachment" Kw 0 "scroll fixed local"
    BlendMode "mix-blend-mode" Kw 0 "normal multiply screen overlay darken lighten color-dodge color-burn hard-light soft-light difference exclusion hue saturation color luminosity plus-lighter"
    Isolation "isolation" Kw 0 "auto isolate"
    Appearance "appearance" Kw 0 "none auto button textfield textarea menulist checkbox radio searchfield"
    Resize "resize" Kw 0 "none both horizontal vertical"
    Cursor "cursor" Kw 1 "auto pointer default text move wait help progress not-allowed crosshair grab grabbing zoom-in zoom-out col-resize row-resize n-resize e-resize s-resize w-resize ne-resize nw-resize se-resize sw-resize ew-resize ns-resize no-drop copy alias context-menu vertical-text all-scroll cell none"
    ScrollBehavior "scroll-behavior" Kw 0 "auto smooth"
    GridAutoFlow "grid-auto-flow" Kw 0 "row column"
    FillRule "fill-rule" Kw 1 "nonzero evenodd"
    ClipRule "clip-rule" Kw 1 "nonzero evenodd"
    StrokeLinecap "stroke-linecap" Kw 1 "butt round square"
    StrokeLinejoin "stroke-linejoin" Kw 1 "miter round bevel"
    TextAnchor "text-anchor" Kw 1 "start middle end"
    FontVariant "font-variant" Kw 1 "normal small-caps"
    TransformStyle "transform-style" Kw 0 "flat preserve-3d"
    BackfaceVisibility "backface-visibility" Kw 0 "visible hidden"
    TextWrap "text-wrap" Kw 1 "wrap nowrap balance pretty"
    Hyphens "hyphens" Kw 1 "manual none auto"
    TextRendering "text-rendering" Kw 1 "auto optimizelegibility optimizespeed geometricprecision"
    ContentVisibility "content-visibility" Kw 0 "visible hidden auto"
    BreakInside "break-inside" Kw 0 "auto avoid"
    BoxDecorationBreak "box-decoration-break" Kw 0 "slice clone"
    FontSmoothing "-webkit-font-smoothing" Kw 1 "auto antialiased subpixel-antialiased none"
    ColorScheme "color-scheme" Kw 1 "normal light dark"
    BoxOrient "-webkit-box-orient" Kw 0 "horizontal vertical"

    Width "width" Len 0 "auto min-content max-content fit-content stretch"
    Height "height" Len 0 "auto min-content max-content fit-content stretch"
    MinWidth "min-width" Len 0 "auto min-content max-content fit-content"
    MinHeight "min-height" Len 0 "auto min-content max-content fit-content"
    MaxWidth "max-width" Len 0 "none min-content max-content fit-content"
    MaxHeight "max-height" Len 0 "none min-content max-content fit-content"
    MarginTop "margin-top" Len 0 "0 auto"
    MarginRight "margin-right" Len 0 "0 auto"
    MarginBottom "margin-bottom" Len 0 "0 auto"
    MarginLeft "margin-left" Len 0 "0 auto"
    PaddingTop "padding-top" Len 0 "0"
    PaddingRight "padding-right" Len 0 "0"
    PaddingBottom "padding-bottom" Len 0 "0"
    PaddingLeft "padding-left" Len 0 "0"
    BorderTopWidth "border-top-width" Len 0 "medium thin thick"
    BorderRightWidth "border-right-width" Len 0 "medium thin thick"
    BorderBottomWidth "border-bottom-width" Len 0 "medium thin thick"
    BorderLeftWidth "border-left-width" Len 0 "medium thin thick"
    OutlineWidth "outline-width" Len 0 "medium thin thick"
    Top "top" Len 0 "auto"
    Right "right" Len 0 "auto"
    Bottom "bottom" Len 0 "auto"
    Left "left" Len 0 "auto"
    FlexBasis "flex-basis" Len 0 "auto content min-content max-content fit-content"
    RowGap "row-gap" Len 0 "normal"
    ColumnGap "column-gap" Len 0 "normal"
    RadiusTL "border-top-left-radius" Len 0 "0"
    RadiusTR "border-top-right-radius" Len 0 "0"
    RadiusBR "border-bottom-right-radius" Len 0 "0"
    RadiusBL "border-bottom-left-radius" Len 0 "0"
    TextIndent "text-indent" Len 1 "0"
    LetterSpacing "letter-spacing" Len 1 "normal"
    WordSpacing "word-spacing" Len 1 "0 normal"
    OutlineOffset "outline-offset" Len 0 "0"
    FontSize "font-size" Len 1 "medium"
    LineHeight "line-height" Len 1 "normal"
    VerticalAlign "vertical-align" Len 0 "baseline top middle bottom sub super text-top text-bottom"
    ColumnWidth "column-width" Len 0 "auto"
    StrokeWidth "stroke-width" Len 1 "1"
    StrokeDashoffset "stroke-dashoffset" Len 1 "0"
    SpacingH "-spacing-h" Len 1 "0"
    SpacingV "-spacing-v" Len 1 "0"
    Perspective "perspective" Len 0 "none"
    DecorationThickness "text-decoration-thickness" Len 0 "auto"
    UnderlineOffset "text-underline-offset" Len 1 "auto"

    Color "color" Col 1 "canvastext"
    BackgroundColor "background-color" Col 0 "transparent"
    BorderTopColor "border-top-color" Col 0 "currentcolor"
    BorderRightColor "border-right-color" Col 0 "currentcolor"
    BorderBottomColor "border-bottom-color" Col 0 "currentcolor"
    BorderLeftColor "border-left-color" Col 0 "currentcolor"
    OutlineColor "outline-color" Col 0 "currentcolor"
    TextDecorationColor "text-decoration-color" Col 0 "currentcolor"
    CaretColor "caret-color" Col 1 "currentcolor"
    AccentColor "accent-color" Col 1 "currentcolor"
    StopColor "stop-color" Col 0 "black"

    Opacity "opacity" Num 0 "1"
    FlexGrow "flex-grow" Num 0 "0"
    FlexShrink "flex-shrink" Num 0 "1"
    Order "order" Num 0 "0"
    ZIndex "z-index" Num 0 "auto"
    FontWeight "font-weight" Num 1 "400"
    FillOpacity "fill-opacity" Num 1 "1"
    StrokeOpacity "stroke-opacity" Num 1 "1"
    TabSize "tab-size" Num 1 "8"
    ColumnCount "column-count" Num 0 "auto"
    LineClamp "-webkit-line-clamp" Num 0 "none"
    StrokeMiterlimit "stroke-miterlimit" Num 1 "4"
    StopOpacity "stop-opacity" Num 0 "1"

    BackgroundImage "background-image" Misc 0 "none"
    BackgroundPosition "background-position" Misc 0 "0% 0%"
    BackgroundSize "background-size" Misc 0 "auto"
    BackgroundRepeat "background-repeat" Misc 0 "repeat"
    BackgroundOrigin "background-origin" Misc 0 "padding-box"
    BackgroundClip "background-clip" Misc 0 "border-box"
    FontFamily "font-family" Misc 1 "serif"
    Transform "transform" Misc 0 "none"
    TransformOrigin "transform-origin" Misc 0 "50% 50%"
    Translate "translate" Misc 0 "none"
    Rotate "rotate" Misc 0 "none"
    Scale "scale" Misc 0 "none"
    TextDecorationLine "text-decoration-line" Misc 0 "none"
    TextShadow "text-shadow" Misc 1 "none"
    BoxShadow "box-shadow" Misc 0 "none"
    GridTemplateColumns "grid-template-columns" Misc 0 "none"
    GridTemplateRows "grid-template-rows" Misc 0 "none"
    GridTemplateAreas "grid-template-areas" Misc 0 "none"
    GridAutoColumns "grid-auto-columns" Misc 0 "auto"
    GridAutoRows "grid-auto-rows" Misc 0 "auto"
    GridRowStart "grid-row-start" Misc 0 "auto"
    GridRowEnd "grid-row-end" Misc 0 "auto"
    GridColumnStart "grid-column-start" Misc 0 "auto"
    GridColumnEnd "grid-column-end" Misc 0 "auto"
    Content "content" Misc 0 "normal"
    CounterReset "counter-reset" Misc 0 "none"
    CounterIncrement "counter-increment" Misc 0 "none"
    CounterSet "counter-set" Misc 0 "none"
    Quotes "quotes" Misc 1 "auto"
    Filter "filter" Misc 0 "none"
    BackdropFilter "backdrop-filter" Misc 0 "none"
    ClipPath "clip-path" Misc 0 "none"
    MaskImage "mask-image" Misc 0 "none"
    BorderImage "border-image" Misc 0 "none"
    ObjectPosition "object-position" Misc 0 "50% 50%"
    AspectRatio "aspect-ratio" Misc 0 "auto"
    TransitionProperty "transition-property" Misc 0 "all"
    TransitionDuration "transition-duration" Misc 0 "0s"
    TransitionTiming "transition-timing-function" Misc 0 "ease"
    TransitionDelay "transition-delay" Misc 0 "0s"
    AnimationName "animation-name" Misc 0 "none"
    AnimationDuration "animation-duration" Misc 0 "0s"
    AnimationTiming "animation-timing-function" Misc 0 "ease"
    AnimationDelay "animation-delay" Misc 0 "0s"
    AnimationIterations "animation-iteration-count" Misc 0 "1"
    AnimationDirection "animation-direction" Misc 0 "normal"
    AnimationFill "animation-fill-mode" Misc 0 "none"
    AnimationPlay "animation-play-state" Misc 0 "running"
    SvgFill "fill" Misc 1 "black"
    SvgStroke "stroke" Misc 1 "none"
    StrokeDasharray "stroke-dasharray" Misc 1 "none"
    ListStyleImage "list-style-image" Misc 1 "none"
    WillChange "will-change" Misc 0 "auto"
    TouchAction "touch-action" Misc 0 "auto"
    FontFeature "font-feature-settings" Misc 1 "normal"
    FontVariation "font-variation-settings" Misc 1 "normal"
    FontStretch "font-stretch" Misc 1 "normal"
    FontKerning "font-kerning" Misc 1 "auto"
    FontVariantNumeric "font-variant-numeric" Misc 1 "normal"
    ContainerType "container-type" Misc 0 "normal"
    ContainerName "container-name" Misc 0 "none"
    ContainProp "contain" Misc 0 "none"
    ScrollSnapType "scroll-snap-type" Misc 0 "none"
    ScrollSnapAlign "scroll-snap-align" Misc 0 "none"
    ScrollbarWidth "scrollbar-width" Misc 0 "auto"
    ScrollbarColor "scrollbar-color" Misc 1 "auto"
    ScrollbarGutter "scrollbar-gutter" Misc 0 "auto"
    OverscrollBehavior "overscroll-behavior" Misc 0 "auto"
    PerspectiveOrigin "perspective-origin" Misc 0 "50% 50%"
    ClipRect "clip" Misc 0 "auto"
    DPath "d" Misc 0 "none"
    TextSizeAdjust "text-size-adjust" Misc 1 "auto"
    TapHighlight "-webkit-tap-highlight-color" Misc 1 "transparent"

    Custom "--*" Short 1 ""
    All "all" Short 0 ""
    Margin "margin" Short 0 "margin-top margin-right margin-bottom margin-left"
    Padding "padding" Short 0 "padding-top padding-right padding-bottom padding-left"
    Inset "inset" Short 0 "top right bottom left"
    BorderWidth "border-width" Short 0 "border-top-width border-right-width border-bottom-width border-left-width"
    BorderStyle "border-style" Short 0 "border-top-style border-right-style border-bottom-style border-left-style"
    BorderColor "border-color" Short 0 "border-top-color border-right-color border-bottom-color border-left-color"
    BorderRadius "border-radius" Short 0 "border-top-left-radius border-top-right-radius border-bottom-right-radius border-bottom-left-radius"
    Border "border" Short 0 "border-width border-style border-color"
    BorderTop "border-top" Short 0 "border-top-width border-top-style border-top-color"
    BorderRight "border-right" Short 0 "border-right-width border-right-style border-right-color"
    BorderBottom "border-bottom" Short 0 "border-bottom-width border-bottom-style border-bottom-color"
    BorderLeft "border-left" Short 0 "border-left-width border-left-style border-left-color"
    Outline "outline" Short 0 "outline-width outline-style outline-color"
    Background "background" Short 0 "background-image background-position background-size background-repeat background-attachment background-origin background-clip background-color"
    Font "font" Short 1 "font-style font-variant font-weight font-stretch font-size line-height font-family"
    FlexS "flex" Short 0 "flex-grow flex-shrink flex-basis"
    FlexFlow "flex-flow" Short 0 "flex-direction flex-wrap"
    Gap "gap" Short 0 "row-gap column-gap"
    Overflow "overflow" Short 0 "overflow-x overflow-y"
    ListStyle "list-style" Short 1 "list-style-position list-style-image list-style-type"
    TextDecoration "text-decoration" Short 0 "text-decoration-line text-decoration-style text-decoration-color text-decoration-thickness"
    PlaceContent "place-content" Short 0 "align-content justify-content"
    PlaceItems "place-items" Short 0 "align-items justify-items"
    PlaceSelf "place-self" Short 0 "align-self justify-self"
    GridRow "grid-row" Short 0 "grid-row-start grid-row-end"
    GridColumn "grid-column" Short 0 "grid-column-start grid-column-end"
    GridArea "grid-area" Short 0 "grid-row-start grid-column-start grid-row-end grid-column-end"
    GridTemplate "grid-template" Short 0 "grid-template-rows grid-template-columns grid-template-areas"
    GridS "grid" Short 0 "grid-template-rows grid-template-columns grid-template-areas grid-auto-rows grid-auto-columns grid-auto-flow"
    BorderSpacing "border-spacing" Short 1 "-spacing-h -spacing-v"
    Transition "transition" Short 0 "transition-property transition-duration transition-timing-function transition-delay"
    Animation "animation" Short 0 "animation-duration animation-timing-function animation-delay animation-iteration-count animation-direction animation-fill-mode animation-play-state animation-name"
    Columns "columns" Short 0 "column-width column-count"
    MarginInline "margin-inline" Short 0 "margin-left margin-right"
    MarginBlock "margin-block" Short 0 "margin-top margin-bottom"
    PaddingInline "padding-inline" Short 0 "padding-left padding-right"
    PaddingBlock "padding-block" Short 0 "padding-top padding-bottom"
    InsetInline "inset-inline" Short 0 "left right"
    InsetBlock "inset-block" Short 0 "top bottom"
    BorderInline "border-inline" Short 0 "border-left border-right"
    BorderBlock "border-block" Short 0 "border-top border-bottom"
}
pub const LEN0: usize = P::Width as usize;
pub const COL0: usize = P::Color as usize;
pub const NUM0: usize = P::Opacity as usize;
pub const MISC0: usize = P::BackgroundImage as usize;
pub const SHORT0: usize = P::Custom as usize;
impl P {
    pub fn info(self) -> &'static (P, &'static str, Ty, bool, &'static str) {
        &PROPS[self as usize]
    }
    pub fn name(self) -> &'static str {
        self.info().1
    }
    pub fn ty(self) -> Ty {
        self.info().2
    }
    /// Looks a property up by (lower-case) name, including legacy aliases and
    /// flow-relative names, which map to physical ones for left-to-right text.
    pub fn parse(s: &str) -> Option<P> {
        if s.starts_with("--") {
            return Some(P::Custom);
        }
        if let Some(p) = find(s) {
            return Some(p);
        }
        let s = s
            .strip_prefix("-webkit-")
            .or_else(|| s.strip_prefix("-moz-"))
            .or_else(|| s.strip_prefix("-ms-"))
            .unwrap_or(s);
        let a = match s {
            "word-wrap" => "overflow-wrap",
            "grid-gap" => "gap",
            "grid-row-gap" => "row-gap",
            "grid-column-gap" => "column-gap",
            "inline-size" => "width",
            "block-size" => "height",
            "min-inline-size" => "min-width",
            "min-block-size" => "min-height",
            "max-inline-size" => "max-width",
            "max-block-size" => "max-height",
            "margin-inline-start" => "margin-left",
            "margin-inline-end" => "margin-right",
            "margin-block-start" => "margin-top",
            "margin-block-end" => "margin-bottom",
            "padding-inline-start" => "padding-left",
            "padding-inline-end" => "padding-right",
            "padding-block-start" => "padding-top",
            "padding-block-end" => "padding-bottom",
            "inset-inline-start" => "left",
            "inset-inline-end" => "right",
            "inset-block-start" => "top",
            "inset-block-end" => "bottom",
            "border-inline-start" => "border-left",
            "border-inline-end" => "border-right",
            "border-block-start" => "border-top",
            "border-block-end" => "border-bottom",
            "border-inline-start-width" => "border-left-width",
            "border-inline-end-width" => "border-right-width",
            "border-inline-start-color" => "border-left-color",
            "border-inline-end-color" => "border-right-color",
            "border-inline-start-style" => "border-left-style",
            "border-inline-end-style" => "border-right-style",
            "border-start-start-radius" => "border-top-left-radius",
            "border-start-end-radius" => "border-top-right-radius",
            "border-end-end-radius" => "border-bottom-right-radius",
            "border-end-start-radius" => "border-bottom-left-radius",
            "line-clamp" => "-webkit-line-clamp",
            "box-orient" => "-webkit-box-orient",
            "text-wrap-mode" => "text-wrap",
            "page-break-inside" => "break-inside",
            "font-smoothing" => "-webkit-font-smoothing",
            "text-fill-color" => "color",
            "box-flex" => "flex-grow",
            "box-align" => "align-items",
            "box-pack" => "justify-content",
            "mask" => "mask-image",
            "text-decoration-skip-ink" => return None,
            s => s,
        };
        find(a)
    }
    /// The same property of the opposite side, left for right.
    pub fn mirrored(self) -> P {
        use P::*;
        match self {
            MarginLeft => MarginRight,
            MarginRight => MarginLeft,
            PaddingLeft => PaddingRight,
            PaddingRight => PaddingLeft,
            Left => Right,
            Right => Left,
            BorderLeftWidth => BorderRightWidth,
            BorderRightWidth => BorderLeftWidth,
            BorderLeftStyle => BorderRightStyle,
            BorderRightStyle => BorderLeftStyle,
            BorderLeftColor => BorderRightColor,
            BorderRightColor => BorderLeftColor,
            BorderLeft => BorderRight,
            BorderRight => BorderLeft,
            RadiusTL => RadiusTR,
            RadiusTR => RadiusTL,
            RadiusBL => RadiusBR,
            RadiusBR => RadiusBL,
            p => p,
        }
    }
}
