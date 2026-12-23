(deftemplate item (slot n (type INTEGER) (range 1 5)) (multislot m (cardinality 0 2)))
(deffunction change (?f) (duplicate ?f (n 2) (n 3)))
