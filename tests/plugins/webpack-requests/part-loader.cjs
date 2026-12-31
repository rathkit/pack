// Like the loaders of component files: the file is a module that asks for a part of itself, with these loaders and under a name that says what the part is.
module.exports = function (source) {
  if (this.resourceQuery === '?block') {
    const { join } = this.getOptions();
    return `import helper from './helper.cjs';\nconst value: string = helper(${JSON.stringify(join([source.trim(), 'options']))});\nexport default value;`;
  }
  return `export { default } from ${JSON.stringify(`${this.resourcePath}.ts?block!=!${this.loaders[0].request}!${this.resourcePath}?block`)};`;
};
