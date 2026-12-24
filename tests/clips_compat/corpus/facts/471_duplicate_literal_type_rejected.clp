(deftemplate item (slot n (type INTEGER) (range 1 5)) (multislot m (cardinality 0 2)))
(defrule r ?f <- (item (n 1)) => (duplicate ?f (n abc)))
