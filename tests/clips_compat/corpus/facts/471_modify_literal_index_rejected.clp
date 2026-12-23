(deftemplate item (slot n (type INTEGER) (range 1 5)) (multislot m (cardinality 0 2)))
(deffacts d (item (n 1)))
(defrule r => (modify 1 (n 2)))
