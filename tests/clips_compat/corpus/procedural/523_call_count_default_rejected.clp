; The argument count of a deffunction call is checked when it is loaded.
(deffunction f (?a ?b) (+ ?a ?b))
(deftemplate t (slot a (default-dynamic (f 1))))
