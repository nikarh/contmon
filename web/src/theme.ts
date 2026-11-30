import { createTheme, type MantineColorsTuple } from '@mantine/core'

// Signal: the one accent, a cool teal, for what's actionable and current.
const signal: MantineColorsTuple = [
  '#e3fbf8',
  '#c4f2ec',
  '#8fe4da',
  '#57d5c8',
  '#2fc8b9',
  '#16b3a4',
  '#0e9284',
  '#0b7368',
  '#08554d',
  '#053833',
]

// Slate: cool near-blacks for the dark scheme (Mantine reads text from [0], surfaces from [6]..[8]).
const dark: MantineColorsTuple = [
  '#e6e9ec',
  '#bcc3ca',
  '#8b949e',
  '#606a74',
  '#424a53',
  '#2e353c',
  '#20262c',
  '#181c21',
  '#111418',
  '#0b0d10',
]

export const theme = createTheme({
  primaryColor: 'signal',
  primaryShade: { light: 7, dark: 4 },
  colors: { signal, dark },
  autoContrast: true,
  luminanceThreshold: 0.35,
  fontFamily: "'IBM Plex Sans Variable', ui-sans-serif, system-ui, sans-serif",
  fontFamilyMonospace: "'JetBrains Mono Variable', ui-monospace, monospace",
  headings: {
    fontFamily: "'IBM Plex Sans Variable', ui-sans-serif, system-ui, sans-serif",
    fontWeight: '620',
  },
  defaultRadius: 'sm',
  radius: { xs: '3px', sm: '5px', md: '8px', lg: '12px', xl: '18px' },
  cursorType: 'pointer',
  focusRing: 'auto',
  components: {
    Button: { defaultProps: { fw: 600, autoContrast: true } },
    ActionIcon: { defaultProps: { variant: 'subtle', color: 'gray' } },
    Badge: { defaultProps: { radius: 'xs', variant: 'light' } },
    Tooltip: {
      defaultProps: {
        withArrow: true,
        openDelay: 150,
        events: { hover: true, focus: true, touch: true },
      },
    },
    Modal: {
      defaultProps: { removeScrollProps: { removeScrollBar: false }, radius: 'md', centered: true },
    },
    Drawer: { defaultProps: { removeScrollProps: { removeScrollBar: false } } },
    // Dropdowns placed against the viewport: placed on the page, one opened in a modal makes Firefox for Android
    // scroll the page under it, slide its toolbar, and place the dropdown again, without end.
    Combobox: { defaultProps: { floatingStrategy: 'fixed' } },
  },
})
