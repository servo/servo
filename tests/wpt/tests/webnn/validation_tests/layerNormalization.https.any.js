// META: title=validation tests for WebNN API layerNormalization operation
// META: global=window
// META: variant=?cpu
// META: variant=?gpu
// META: variant=?npu
// META: script=../resources/utils_validation.js

'use strict';

const kExampleInputDescriptor = {
  dataType: 'float32',
  shape: [2, 2]
};

validateInputFromAnotherBuilder('layerNormalization');

multi_builder_test(async (t, builder, otherBuilder) => {
  const scaleFromOtherBuilder =
      otherBuilder.input('scale', kExampleInputDescriptor);
  const options = {scale: scaleFromOtherBuilder};

  const input = builder.input('input', kExampleInputDescriptor);
  assert_throws_js(TypeError, () => builder.layerNormalization(input, options));
}, '[layerNormalization] throw if scale option is from another builder');

multi_builder_test(async (t, builder, otherBuilder) => {
  const biasFromOtherBuilder =
      otherBuilder.input('bias', kExampleInputDescriptor);
  const options = {bias: biasFromOtherBuilder};

  const input = builder.input('input', kExampleInputDescriptor);
  assert_throws_js(TypeError, () => builder.layerNormalization(input, options));
}, '[layerNormalization] throw if bias option is from another builder');

const label = 'instance_normalization';
const tests = [
  {
    name: '[layerNormalization] Test with default options for scalar input.',
    input: {dataType: 'float32', shape: []},
    output: {dataType: 'float32', shape: []},
  },
  {
    name: '[layerNormalization] Test when the input data type is float16.',
    input: {dataType: 'float16', shape: []},
    output: {dataType: 'float16', shape: []},
    options: {label}
  },
  {
    name: '[layerNormalization] Test with given axes.',
    input: {dataType: 'float32', shape: [1, 2, 3, 4]},
    options: {
      axes: [3],
    },
    output: {dataType: 'float32', shape: [1, 2, 3, 4]},
  },
  {
    name: '[layerNormalization] Test with given scale.',
    input: {dataType: 'float32', shape: [1, 2, 3, 4]},
    options: {
      scale: {dataType: 'float32', shape: [2, 3, 4]},
    },
    output: {dataType: 'float32', shape: [1, 2, 3, 4]},
  },
  {
    name: '[layerNormalization] Test with a non-default epsilon value.',
    input: {dataType: 'float32', shape: [1, 2, 3, 4]},
    options: {
      epsilon: 1e-4,  // default epsilon=1e-5
    },
    output: {dataType: 'float32', shape: [1, 2, 3, 4]},
  },
  {
    name: '[layerNormalization] Test with given axes, scale and bias.',
    input: {dataType: 'float32', shape: [1, 2, 3, 4]},
    options: {
      scale: {dataType: 'float32', shape: [3, 4]},
      bias: {dataType: 'float32', shape: [3, 4]},
      axes: [2, 3],
    },
    output: {dataType: 'float32', shape: [1, 2, 3, 4]},
  },
  {
    name: '[layerNormalization] Test with nonconsecutive axes.',
    input: {dataType: 'float32', shape: [1, 2, 3, 4, 5, 6]},
    options: {
      scale: {dataType: 'float32', shape: [2, 4, 6]},
      bias: {dataType: 'float32', shape: [2, 4, 6]},
      axes: [1, 3, 5],
    },
    output: {dataType: 'float32', shape: [1, 2, 3, 4, 5, 6]},
  },
  {
    name: '[layerNormalization] Test with axes in descending order.',
    input: {dataType: 'float32', shape: [1, 2, 3, 4, 5, 6]},
    options: {
      scale: {dataType: 'float32', shape: [6, 5, 4, 3, 2]},
      bias: {dataType: 'float32', shape: [6, 5, 4, 3, 2]},
      axes: [5, 4, 3, 2, 1]
    },
    output: {dataType: 'float32', shape: [1, 2, 3, 4, 5, 6]},
  },
  {
    name:
        '[layerNormalization] Throw if the input data type is not one of the floating point types.',
    input: {dataType: 'uint32', shape: [1, 2, 3, 4]},
    options: {label}
  },
  {
    name:
        '[layerNormalization] Throw if the axis is greater than the input rank.',
    input: {dataType: 'float32', shape: [1, 2, 3, 4]},
    options: {
      axes: [1, 2, 4],
      label: label,
    },
  },
  {
    name: '[layerNormalization] Throw if the axes have duplications.',
    input: {dataType: 'float32', shape: [1, 2, 3, 4]},
    options: {
      axes: [3, 3],
      label: label,
    },
  },
  {
    name:
        '[layerNormalization] Throw if the bias data type doesn\'t match input data type',
    input: {dataType: 'float32', shape: [1, 2, 3, 4]},
    options: {
      scale: {dataType: 'float32', shape: [3, 4]},
      bias: {dataType: 'float16', shape: [3, 4]},
      axes: [2, 3],
      label: label,
    },
  },
  {
    name:
        '[layerNormalization] Throw if the scale data type doesn\'t match input data type',
    input: {dataType: 'float32', shape: [1, 2, 3, 4]},
    options: {
      scale: {dataType: 'float16', shape: [3, 4]},
      bias: {dataType: 'float32', shape: [3, 4]},
      axes: [2, 3],
      label: label,
    },
  },
  {
    name:
        '[layerNormalization] Throw if the bias dimensions doesn\'t match axis dimensions.',
    input: {dataType: 'float32', shape: [1, 2, 3, 4]},
    options: {
      bias: {
        dataType: 'float32',
        shape: [3, 3, 4]
      },  // for 4D input, default axes = [1,2,3]
      label: label,
    },
  },
  {
    name:
        '[layerNormalization] Throw if the scale dimensions doesn\'t match axis dimensions.',
    input: {dataType: 'float32', shape: [1, 2, 3, 4]},
    options: {
      scale: {
        dataType: 'float32',
        shape: [3, 3, 4]
      },  // for 4D input, default axes = [1,2,3]
      label: label,
    },
  },
  {
    name:
        '[layerNormalization] Throw if the bias rank doesn\'t match axis rank.',
    input: {dataType: 'float32', shape: [1, 2, 3, 4]},
    options: {
      bias: {
        dataType: 'float32',
        shape: [1, 2, 3, 4]
      },  // for 4D input, default axes = [1,2,3]
      label: label,
    },
  },
  {
    name:
        '[layerNormalization] Throw if the scale rank doesn\'t match axis rank.',
    input: {dataType: 'float32', shape: [1, 2, 3, 4]},
    options: {
      scale: {
        dataType: 'float32',
        shape: [1, 2, 3, 4]
      },  // for 4D input, default axes = [1,2,3]
      label: label,
    },
  },
];

tests.forEach(
    test => promise_test(async t => {
      const builder = new MLGraphBuilder(context);
      const input = builder.input('input', test.input);

      if (test.options && test.options.bias) {
        test.options.bias = builder.input('bias', test.options.bias);
      }
      if (test.options && test.options.scale) {
        test.options.scale = builder.input('scale', test.options.scale);
      }

      if (test.output &&
          context.opSupportLimits().layerNormalization.input.dataTypes.includes(
              test.input.dataType)) {
        const output = builder.layerNormalization(input, test.options);
        assert_equals(output.dataType, test.output.dataType);
        assert_array_equals(output.shape, test.output.shape);
      } else {
        const regrexp = new RegExp('\\[' + label + '\\]');
        assert_throws_with_label(
            () => builder.layerNormalization(input, test.options), regrexp);
      }
    }, test.name));

validateOperandRankOutOfRange('layerNormalization', 'input',
                              (builder, input) => {
                                return builder.layerNormalization(input);
                              });

// Cartesian iteration over (input rank, scale/bias rank) pairs allowed by
// opSupportLimits. With options.axes = [0, ..., scaleRank - 1] the required
// scale/bias shape equals input.shape[0:scaleRank]; with uniform
// [kExampleDimSize] dims this always matches. Skip pairs where scaleRank
// exceeds inputRank (scale/bias must select a subset of input axes).
promise_test(async t => {
  const opLimits = context.opSupportLimits().layerNormalization;
  if (!opLimits)
    return;
  const {min: inputMin, max: inputMax} = opLimits.input.rankRange;
  const {min: scaleMin, max: scaleMax} = opLimits.scale.rankRange;
  const inputDataTypeInfo = pickSupportedDataTypeInfo(opLimits.input);
  if (!inputDataTypeInfo)
    return;
  for (let inputRank = inputMin; inputRank <= inputMax; inputRank++) {
    // First, verify layerNormalization accepts input at every rank with
    // no scale/bias (default axes).
    {
      const builder = new MLGraphBuilder(context);
      const input = buildInputOperand(builder, 'input', inputDataTypeInfo,
                                      Array(inputRank).fill(kExampleDimSize));
      const output = builder.layerNormalization(input);
      assert_true(output instanceof MLOperand,
                  `input rank ${inputRank} (no scale/bias) should be accepted`);
    }
    // Then also exercise every scale/bias rank whose derived axes select a
    // subset of input's axes. Skip pairs where scaleRank exceeds inputRank
    // (scale/bias must select a subset of input axes).
    for (let scaleRank = scaleMin; scaleRank <= scaleMax; scaleRank++) {
      if (scaleRank > inputRank)
        continue;
      const builder = new MLGraphBuilder(context);
      const input = buildInputOperand(builder, 'input', inputDataTypeInfo,
                                      Array(inputRank).fill(kExampleDimSize));
      const scale = buildInputOperand(builder, 'scale', inputDataTypeInfo,
                                      Array(scaleRank).fill(kExampleDimSize));
      const bias = buildInputOperand(builder, 'bias', inputDataTypeInfo,
                                     Array(scaleRank).fill(kExampleDimSize));
      const axes = Array.from({length: scaleRank}, (_, i) => i);
      const output = builder.layerNormalization(input, {axes, scale, bias});
      assert_true(output instanceof MLOperand,
                  `(input rank ${inputRank}, scale/bias rank ${
                      scaleRank}) should be accepted`);
    }
  }
}, '[layerNormalization] accept every (input rank, scale/bias rank) pair allowed by opSupportLimits');
