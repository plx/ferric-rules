(deftemplate item (multislot tags (cardinality 0 1)))
(defrule r (n ?x) => (assert (item (tags a b ?x))))
