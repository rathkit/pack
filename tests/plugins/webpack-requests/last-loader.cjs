module.exports = (source) => source.replace('export default value', 'export default (value + " last")');
