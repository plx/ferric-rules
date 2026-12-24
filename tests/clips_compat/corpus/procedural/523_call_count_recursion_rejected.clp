; The argument count of a deffunction call is checked when it is loaded.
(deffunction f (?a ?b) (+ ?a ?b))
(deffunction g (?n) (if (> ?n 0) then (g)))
