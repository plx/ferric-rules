; `=` in a slot must introduce a call, also when a variable follows it.
(deftemplate item (slot n))

(defrule bad
  (go ?x)
  =>
  (assert (item (n = ?x))))
