; The number and types of the arguments are known when the call runs.
(defglobal ?*pair* = (create$ 1 2) ?*one* = 1 ?*none* = (create$) ?*words* = (create$ a b))
(deffunction two (?a ?b) (create$ ?a ?b))
(defmethod kind ((?a INTEGER)) integer)
(defrule start => (printout t (two $?*words*) (kind ?*one*) crlf))
