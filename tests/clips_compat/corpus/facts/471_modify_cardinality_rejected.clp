(deftemplate item (slot n (type INTEGER) (range 1 5)) (multislot m (cardinality 0 2)))
(defrule r (size ?x) ?f <- (item) => (if (> ?x 1) then (modify ?f (m a b ?x c))))
