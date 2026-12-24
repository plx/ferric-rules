; `=` introduces a value, and a value cannot be a slot.
(deftemplate t (slot s))
(deffunction s (?x) ?x)
(defrule r => (assert (t =(s 1))))
