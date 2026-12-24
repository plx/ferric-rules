; The same holds for a loop without a variable.
(defrule bad
  =>
  (loop-for-count 2 x))
