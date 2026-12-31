module.exports = function (code, map, meta) { return code.replace("'lazy'", JSON.stringify('lazy ' + map?.sources + ' ' + meta?.said)); };
