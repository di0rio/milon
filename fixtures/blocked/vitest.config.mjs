// Stands in for @vitejs/plugin-react with a `babel` option, which changes the code.
export default { plugins: [{ name: 'vite:react-babel', transform: code => ({ code }) }] }
